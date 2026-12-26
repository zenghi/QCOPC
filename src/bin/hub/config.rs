//! Runtime configuration is operator-supplied only. A tenant cannot choose an
//! upstream address, subscription, license verification key or secondary token.
use anyhow::{anyhow, ensure, Result};
use ring::signature::{UnparsedPublicKey, ED25519};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet},
    env,
    net::Ipv4Addr,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    id: String,
    host: String,
    port: u16,
    billing: Billing,
}

#[derive(Deserialize)]
#[serde(tag = "provider", rename_all = "lowercase", deny_unknown_fields)]
pub(super) enum Billing {
    Stripe {
        customer: String,
        subscription: String,
        price: String,
    },
    License {
        serial: String,
        expires_at: i64,
        signature: String,
    },
}

pub(super) struct Tenant {
    pub id: String,
    pub port: u16,
    pub token: String,
    pub backend_token: String,
    pub billing: Billing,
    pub scope: String,
}

pub(super) struct Stripe {
    pub host: String,
    pub secret: String,
    pub live: bool,
}

pub(super) struct Configured {
    pub tenants: HashMap<String, Tenant>,
    pub stripe: Option<Stripe>,
}

pub(super) fn domain(s: &str) -> bool {
    s.len() <= 253
        && s.contains('.')
        && s.parse::<Ipv4Addr>().is_err()
        && s.split('.').all(|part| {
            !part.is_empty()
                && part.len() <= 63
                && !part.starts_with('-')
                && !part.ends_with('-')
                && part
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        })
}

fn id(s: &str) -> bool {
    (1..=128).contains(&s.len())
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

pub(super) fn hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N || !s.is_ascii() {
        return None;
    }
    let mut bytes = [0; N];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(bytes)
}

fn valid_license(
    public: &str,
    sig: &str,
    name: &str,
    host: &str,
    serial: &str,
    until: i64,
) -> bool {
    let (Some(pk), Some(signature)) = (hex::<32>(public), hex::<64>(sig)) else {
        return false;
    };
    let message = format!("qcopc-license-v1\n{name}\n{host}\n{serial}\n{until}");
    UnparsedPublicKey::new(&ED25519, pk)
        .verify(message.as_bytes(), &signature)
        .is_ok()
}

impl Configured {
    pub fn load(bound_port: u16) -> Result<Self> {
        let read = |k: &str| env::var(k).map_err(|_| anyhow!("缺少或无法读取 {k}"));
        let list: Vec<Config> = serde_json::from_str(&read("QCO_HUB_TENANTS")?)
            .map_err(|_| anyhow!("QCO_HUB_TENANTS 应为企业配置数组，请检查字段和类型"))?;
        ensure!(!list.is_empty(), "至少配置一家企业");
        let mut secrets = HashSet::new();
        let mut credential = |key: &str| -> Result<String> {
            let value = read(key)?;
            ensure!(
                value.len() >= 32 && value.bytes().all(|b| b.is_ascii_graphic()),
                "企业和计费令牌至少应有 32 位随机可见 ASCII 字符"
            );
            ensure!(
                secrets.insert(value.clone()),
                "不同企业和角色必须使用独立凭证"
            );
            Ok(value)
        };
        let stripe = if list
            .iter()
            .any(|c| matches!(c.billing, Billing::Stripe { .. }))
        {
            let host = read("QCO_HUB_BILLING_HOST")?;
            ensure!(domain(&host), "计费域名无效");
            let secret = credential("QCO_STRIPE_WEBHOOK_SECRET")?;
            ensure!(secret.starts_with("whsec_"), "请使用 Stripe 端点签名密钥");
            let live = match read("QCO_STRIPE_MODE")?.as_str() {
                "live" => true,
                "test" => false,
                _ => anyhow::bail!("QCO_STRIPE_MODE 只能为 live 或 test"),
            };
            Some(Stripe { host, secret, live })
        } else {
            None
        };
        let mut tenants = HashMap::new();
        let mut ids = HashSet::new();
        let mut ports = HashSet::from([bound_port]);
        let mut subscriptions = HashSet::new();
        for item in list {
            ensure!(
                item.id.len() <= 32
                    && !item.id.is_empty()
                    && item
                        .id
                        .bytes()
                        .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
                    && ids.insert(item.id.clone()),
                "企业 ID 必须唯一且为 1 到 32 位小写字母或数字"
            );
            ensure!(
                domain(&item.host)
                    && !tenants.contains_key(&item.host)
                    && stripe.as_ref().is_none_or(|s| s.host != item.host),
                "企业域名无效或重复"
            );
            ensure!(
                item.port >= 1024 && ports.insert(item.port),
                "后端回环端口无效、重复或与网关冲突"
            );
            let prefix = format!("QCO_HUB_{}", item.id.to_ascii_uppercase());
            let token = credential(&format!("{prefix}_TOKEN"))?;
            let backend_token = credential(&format!("{prefix}_BACKEND_TOKEN"))?;
            let scope = match &item.billing {
                Billing::Stripe {
                    customer,
                    subscription,
                    price,
                } => {
                    ensure!(
                        id(customer)
                            && customer.starts_with("cus_")
                            && id(subscription)
                            && subscription.starts_with("sub_")
                            && id(price)
                            && price.starts_with("price_")
                            && subscriptions.insert(subscription.clone()),
                        "Stripe 订阅标识无效或重复"
                    );
                    let live = stripe.as_ref().is_some_and(|s| s.live);
                    format!(
                        "{}:{}:{live}:{customer}:{subscription}:{price}",
                        item.id, item.host
                    )
                }
                Billing::License {
                    serial,
                    expires_at,
                    signature,
                } => {
                    ensure!(
                        id(serial)
                            && *expires_at > 0
                            && valid_license(
                                &read("QCO_HUB_LICENSE_PUBLIC_KEY")?,
                                signature,
                                &item.id,
                                &item.host,
                                serial,
                                *expires_at
                            ),
                        "企业离线授权无效，请核实签发信息"
                    );
                    String::new()
                }
            };
            tenants.insert(
                item.host,
                Tenant {
                    id: item.id,
                    port: item.port,
                    token,
                    backend_token,
                    billing: item.billing,
                    scope,
                },
            );
        }
        Ok(Self { tenants, stripe })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::{
        rand::SystemRandom,
        signature::{Ed25519KeyPair, KeyPair},
    };

    #[test]
    fn signed_grant_pins_host_tenant_and_expiry() {
        let key = Ed25519KeyPair::generate_pkcs8(&SystemRandom::new()).unwrap();
        let key = Ed25519KeyPair::from_pkcs8(key.as_ref()).unwrap();
        let hexify = |bytes: &[u8]| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
        let public = hexify(key.public_key().as_ref());
        let sig = hexify(
            key.sign(b"qcopc-license-v1\nalpha\nalpha.example\nL1\n2100000000")
                .as_ref(),
        );
        assert!(valid_license(
            &public,
            &sig,
            "alpha",
            "alpha.example",
            "L1",
            2100000000
        ));
        assert!(!valid_license(
            &public,
            &sig,
            "beta",
            "alpha.example",
            "L1",
            2100000000
        ));
        assert!(!valid_license(
            &public,
            &sig,
            "alpha",
            "beta.example",
            "L1",
            2100000000
        ));
        assert!(!valid_license(
            &public,
            &sig,
            "alpha",
            "alpha.example",
            "L1",
            2100000001
        ));
    }
}
