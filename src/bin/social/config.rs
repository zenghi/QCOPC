use anyhow::{anyhow, ensure, Result};
use serde::Deserialize;
use std::env;
use url::Url;

pub struct Telegram {
    pub token: String,
    pub channel: i64,
    pub discussion: Option<i64>,
    pub bot: String,
}

pub struct Mastodon {
    pub origin: String,
    pub token: String,
    pub id: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rule {
    pub trigger: String,
    pub reply: String,
}

pub struct WeChat {
    pub app_id: String,
    pub secret: String,
    pub thumb: String,
}

pub struct Config {
    pub wechat: Option<WeChat>,
    pub token: String,
    pub owner: Option<String>,
    pub tg: Option<Telegram>,
    pub masto: Option<Mastodon>,
    pub interval: Option<u64>,
    pub control_port: Option<u16>,
    pub rule: Option<Rule>,
    #[cfg(test)]
    pub mock: String,
}

fn read(key: &str) -> Result<Option<String>> {
    env::var_os(key)
        .map(|s| s.into_string().map_err(|_| anyhow!("{key} 编码无效")))
        .transpose()
}
fn need(key: &str) -> Result<String> {
    read(key)?.ok_or_else(|| anyhow!("缺少 {key}"))
}
pub fn decimal(s: &str) -> bool {
    !s.is_empty() && s.len() <= 30 && !s.starts_with('0') && s.bytes().all(|b| b.is_ascii_digit())
}

fn chat(s: &str) -> Result<i64> {
    let id = s
        .parse::<i64>()
        .map_err(|_| anyhow!("Telegram 频道或群组 ID 应为负整数"))?;
    ensure!(id < 0, "Telegram 频道或群组 ID 应为负整数");
    Ok(id)
}

impl Config {
    pub fn load() -> Result<Self> {
        ensure!(
            read("QCO_SOCIAL_ENABLE")?.as_deref() == Some("1"),
            "社会化渠道桥默认关闭，使用前请阅读 docs/social.md"
        );
        let token = need("QCO_PUBLISH_TOKEN")?;
        let owner = read("QCO_SOCIAL_INBOX_TOKEN")?;
        let tg = if let Some(token) = read("QCO_TG_BOT_TOKEN")? {
            let (id, secret) = token
                .split_once(':')
                .ok_or_else(|| anyhow!("机器人令牌格式无效"))?;
            ensure!(
                decimal(id)
                    && secret.len() >= 20
                    && secret
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"_-".contains(&b)),
                "机器人令牌格式无效"
            );
            let channel = chat(&need("QCO_TG_CHAT_ID")?)?;
            let discussion = read("QCO_TG_DISCUSSION_ID")?
                .as_deref()
                .map(chat)
                .transpose()?;
            ensure!(discussion != Some(channel), "频道 ID 和讨论组 ID 应不同");
            Some(Telegram {
                bot: id.to_string(),
                token,
                channel,
                discussion,
            })
        } else {
            None
        };
        let masto = if let Some(token) = read("QCO_MASTODON_TOKEN")? {
            let url =
                Url::parse(&need("QCO_MASTODON_URL")?).map_err(|_| anyhow!("实例地址无效"))?;
            ensure!(
                url.scheme() == "https"
                    && url.has_host()
                    && url.username().is_empty()
                    && url.password().is_none()
                    && url.path() == "/"
                    && url.query().is_none()
                    && url.fragment().is_none(),
                "请指定 Mastodon 实例 HTTPS 根地址"
            );
            let id = need("QCO_MASTODON_ACCOUNT_ID")?;
            ensure!(decimal(&id), "Mastodon 账号 ID 无效");
            Some(Mastodon {
                origin: url.origin().ascii_serialization(),
                token,
                id,
            })
        } else {
            None
        };
        let wechat = if let Some(app_id) = read("QCO_WECHAT_APP_ID")? {
            let secret = need("QCO_WECHAT_SECRET")?;
            let thumb = need("QCO_WECHAT_THUMB_ID")?;
            ensure!(
                owner.is_some()
                    && app_id.starts_with("wx")
                    && app_id.len() <= 64
                    && app_id.bytes().all(|c| c.is_ascii_alphanumeric())
                    && !thumb.is_empty()
                    && thumb.len() <= 512
                    && thumb.bytes().all(|c| c.is_ascii_graphic()),
                "请配置收件箱令牌、公众号 AppID 与永久封面素材 ID"
            );
            Some(WeChat {
                app_id,
                secret,
                thumb,
            })
        } else {
            None
        };
        ensure!(
            tg.is_some() || masto.is_some() || wechat.is_some(),
            "请配置 Telegram、Mastodon 或微信公众号渠道"
        );
        let control_port = read("QCO_SOCIAL_CONTROL_PORT")?
            .map(|s| s.parse::<u16>())
            .transpose()?;
        if let Some(port) = control_port {
            ensure!(
                owner.is_some() && port > 0,
                "联动暂停需要收件箱令牌与有效的主机端口"
            );
        }
        let interval = read("QCO_SOCIAL_SYNC_SECONDS")?
            .map(|s| s.parse::<u64>())
            .transpose()?;
        if let Some(sec) = interval {
            ensure!(
                owner.is_some() && (10..=3600).contains(&sec),
                "自动同步要求收件箱令牌且间隔至少 10 秒至多 3600 秒"
            );
        }
        let rule = if let Some(raw) = read("QCO_TG_AUTO_REPLY")? {
            ensure!(
                owner.is_some() && tg.is_some(),
                "私信回复规则要求 Telegram 和收件箱令牌"
            );
            let r: Rule = serde_json::from_str(&raw).map_err(|_| anyhow!("私信规则格式无效"))?;
            ensure!(
                !r.trigger.trim().is_empty()
                    && r.trigger.chars().count() <= 64
                    && !r.reply.trim().is_empty()
                    && r.reply.chars().count() <= 500
                    && !qcopc::content::contains_private(&r.reply),
                "请检查回复或触发词"
            );
            Some(r)
        } else {
            None
        };
        let cfg = Self {
            token,
            owner,
            tg,
            masto,
            wechat,
            interval,
            control_port,
            rule,
            #[cfg(test)]
            mock: format!(
                "http://127.0.0.1:{}",
                need("QCO_TEST_SOCIAL_PORT")?.parse::<u16>()?
            ),
        };
        let secrets = cfg.secrets();
        for (i, key) in secrets.iter().enumerate() {
            ensure!(
                key.len() >= 20
                    && key.bytes().all(|c| c.is_ascii_graphic())
                    && !secrets[..i].contains(key),
                "各令牌必须有效且互不相同"
            );
        }
        ensure!(
            cfg.token.len() >= 32 && cfg.owner.as_ref().is_none_or(|s| s.len() >= 32),
            "桥令牌和收件箱令牌长度至少 32"
        );
        if let Some(w) = &cfg.wechat {
            ensure!(
                !cfg.leaks(&w.thumb) && !cfg.leaks(&w.app_id),
                "素材标识或 AppID 不能包含密钥"
            );
        }
        if let Some(r) = &cfg.rule {
            ensure!(
                !cfg.leaks(&r.reply) && !cfg.leaks(&r.trigger),
                "规则中不能含令牌"
            );
        }
        Ok(cfg)
    }
    fn secrets(&self) -> Vec<&str> {
        let mut keys = vec![self.token.as_str()];
        if let Some(key) = &self.owner {
            keys.push(key)
        }
        if let Some(t) = &self.tg {
            keys.push(&t.token)
        }
        if let Some(m) = &self.masto {
            keys.push(&m.token)
        }
        if let Some(w) = &self.wechat {
            keys.push(&w.secret)
        }
        keys
    }
    pub fn leaks(&self, s: &str) -> bool {
        self.secrets().iter().any(|k| s.contains(k))
    }
    pub fn scope(&self, platform: &str) -> Option<String> {
        match platform {
            "Telegram" => self.tg.as_ref().map(|tg| {
                format!(
                    "tg:{}:{}:{}",
                    tg.bot,
                    tg.channel,
                    tg.discussion.unwrap_or(0)
                )
            }),
            "Mastodon" => self
                .masto
                .as_ref()
                .map(|m| format!("md:{}:{}", m.origin, m.id)),
            _ => None,
        }
    }
}
