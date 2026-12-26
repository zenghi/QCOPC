//! A single-shop Shopify orders/create webhook. Authenticate the original
//! bytes, project the payload onto inventory fields, and acknowledge only a
//! confirmed ERP import. No Shopify customer record or raw webhook is stored.
use anyhow::{anyhow, ensure, Context, Result};
use axum::{
    body::Bytes,
    extract::{DefaultBodyLimit, State},
    http::{HeaderMap, StatusCode},
    routing::post,
    Router,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use reqwest::{header::HeaderValue, Client};
use ring::{digest, hmac};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, env, net::SocketAddr, sync::Arc, time::Duration};
use url::{Host, Url};

const ROUTE: &str = "/webhooks/shopify/orders/create";
const MAX_BODY: usize = 2 * 1024 * 1024;

struct Bridge {
    shop: String,
    key: hmac::Key,
    url: Url,
    auth: HeaderValue,
    client: Client,
}

// Unknown Shopify fields, including customer details, are ignored by serde.
// No arbitrary JSON object is ever serialized back to the network.
#[derive(Deserialize)]
struct Order {
    id: u64,
    order_number: Option<u64>,
    line_items: Vec<Line>,
    #[serde(default)]
    test: bool,
    cancelled_at: Option<serde::de::IgnoredAny>,
}

#[derive(Serialize, Deserialize)]
struct Line {
    sku: String,
    #[serde(rename(deserialize = "quantity"))]
    qty: u64,
}

#[derive(Serialize)]
struct Import {
    request_id: String,
    number: String,
    lines: Vec<Line>,
}

#[derive(Deserialize)]
struct Receipt {
    accepted: bool,
    order_id: String,
    number: String,
    status: String,
}

fn shop_label(domain: &str) -> Option<&str> {
    domain.strip_suffix(".myshopify.com").filter(|label| {
        (1..=63).contains(&label.len())
            && !label.starts_with('-')
            && !label.ends_with('-')
            && label
                .bytes()
                .all(|ch| ch.is_ascii_lowercase() || ch.is_ascii_digit() || ch == b'-')
    })
}

fn import_url(base: &str) -> Result<Url> {
    let url = Url::parse(base).map_err(|_| anyhow!("QCO_SERVER 地址无效"))?;
    let local = match url.host() {
        Some(Host::Ipv4(ip)) => ip.is_loopback(),
        Some(Host::Ipv6(ip)) => ip.is_loopback(),
        Some(Host::Domain("localhost")) => true,
        _ => false,
    };
    ensure!(
        (url.scheme() == "https" || (local && url.scheme() == "http"))
            && url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "请将 QCO_SERVER 设为 HTTPS 根地址，仅本机回环允许 HTTP"
    );
    url.join("/api/erp/import").context("无法构造导入地址")
}

fn project(order: Order, shop: &str) -> Option<Import> {
    if order.id == 0 || order.line_items.is_empty() {
        return None;
    }
    let mut lines = BTreeMap::<String, u64>::new();
    for line in order.line_items {
        if line.sku.is_empty()
            || line.sku.chars().count() > 64
            || !line
                .sku
                .chars()
                .all(|c| c.is_alphanumeric() || "-._/".contains(c))
            || !(1..=1_000_000).contains(&line.qty)
        {
            return None;
        }
        let total = lines.entry(line.sku).or_default();
        *total = total.checked_add(line.qty)?;
        if *total > 1_000_000 || lines.len() > 32 {
            return None;
        }
    }
    // Shopify's order ID is stable across redeliveries. Delivery/event IDs
    // may change. The shop namespace keeps storefronts separate in one ERP.
    let label = shop_label(shop)?;
    let namespace = if label.len() <= 18 {
        label.to_owned()
    } else {
        let hash = digest::digest(&digest::SHA256, shop.as_bytes());
        hash.as_ref()[..9]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    };
    let number = match order.order_number {
        Some(n) => format!("SHP-{namespace}-{n}-{}", order.id),
        None => format!("SHP-{namespace}-{}", order.id),
    };
    Some(Import {
        request_id: format!("shopify:{shop}:{}", order.id),
        number,
        lines: lines
            .into_iter()
            .map(|(sku, qty)| Line { sku, qty })
            .collect(),
    })
}

fn one<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    let mut values = headers.get_all(name).iter();
    let value = values.next()?.to_str().ok()?;
    values.next().is_none().then_some(value)
}

impl Bridge {
    fn authenticate(&self, headers: &HeaderMap, raw: &[u8]) -> Result<(), StatusCode> {
        let tag = one(headers, "x-shopify-hmac-sha256")
            .and_then(|s| STANDARD.decode(s).ok())
            .ok_or(StatusCode::UNAUTHORIZED)?;
        hmac::verify(&self.key, raw, &tag).map_err(|_| StatusCode::UNAUTHORIZED)?;
        if !one(headers, "x-shopify-shop-domain")
            .is_some_and(|s| s.eq_ignore_ascii_case(&self.shop))
        {
            return Err(StatusCode::FORBIDDEN);
        }
        if one(headers, "x-shopify-topic") != Some("orders/create") {
            return Err(StatusCode::BAD_REQUEST);
        }
        Ok(())
    }

    async fn forward(&self, order: &Import) -> Result<(), StatusCode> {
        let mut response = self
            .client
            .post(self.url.clone())
            .header(reqwest::header::AUTHORIZATION, self.auth.clone())
            .json(order)
            .send()
            .await
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        match response.status() {
            StatusCode::OK => {}
            StatusCode::BAD_REQUEST => return Err(StatusCode::UNPROCESSABLE_ENTITY),
            _ => return Err(StatusCode::SERVICE_UNAVAILABLE),
        }
        let mut raw = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| StatusCode::BAD_GATEWAY)?
        {
            if raw.len() + chunk.len() > 4096 {
                return Err(StatusCode::BAD_GATEWAY);
            }
            raw.extend_from_slice(&chunk);
        }
        let receipt: Receipt = serde_json::from_slice(&raw).map_err(|_| StatusCode::BAD_GATEWAY)?;
        if !receipt.accepted
            || receipt.order_id.is_empty()
            || receipt.number != order.number
            || !matches!(
                receipt.status.as_str(),
                "waiting" | "reserved" | "cancelled" | "shipped"
            )
        {
            return Err(StatusCode::BAD_GATEWAY);
        }
        Ok(())
    }
}

async fn webhook(
    State(bridge): State<Arc<Bridge>>,
    headers: HeaderMap,
    raw: Bytes,
) -> Result<StatusCode, StatusCode> {
    bridge.authenticate(&headers, &raw)?;
    let order: Order = serde_json::from_slice(&raw).map_err(|_| StatusCode::BAD_REQUEST)?;
    drop(raw);
    if order.test || order.cancelled_at.is_some() {
        return Ok(StatusCode::NO_CONTENT);
    }
    let data = project(order, &bridge.shop).ok_or(StatusCode::UNPROCESSABLE_ENTITY)?;
    bridge.forward(&data).await?;
    Ok(StatusCode::OK)
}

#[tokio::main]
async fn main() -> Result<()> {
    let bind: SocketAddr = env::var("QCO_SHOPIFY_BIND")
        .unwrap_or_else(|_| "127.0.0.1:3015".into())
        .parse()
        .context("QCO_SHOPIFY_BIND 格式应为回环 IP 和端口")?;
    ensure!(
        bind.ip().is_loopback(),
        "Shopify 桥仅接受本机回环监听，请在前方配置 HTTPS 反向代理"
    );
    let shop = env::var("QCO_SHOPIFY_SHOP")
        .context("请设置 QCO_SHOPIFY_SHOP")?
        .to_ascii_lowercase();
    ensure!(
        shop_label(&shop).is_some(),
        "请填写商店的 myshopify.com 完整域名"
    );
    let secret = env::var("QCO_SHOPIFY_SECRET").context("请设置 QCO_SHOPIFY_SECRET")?;
    ensure!(
        !secret.is_empty() && secret.bytes().all(|b| b.is_ascii_graphic()),
        "请检查 Shopify Webhook 签名密钥"
    );
    let token = env::var("QCO_ERP_IMPORT_TOKEN").context("请设置 QCO_ERP_IMPORT_TOKEN")?;
    ensure!(
        token.len() >= 32 && token.bytes().all(|b| b.is_ascii_graphic()) && token != secret,
        "导入令牌应为独立的至少 32 位随机可见 ASCII 字符串"
    );
    let mut auth = HeaderValue::from_str(&format!("Bearer {token}"))
        .map_err(|_| anyhow!("导入令牌格式无效"))?;
    auth.set_sensitive(true);
    let url =
        import_url(&env::var("QCO_SERVER").unwrap_or_else(|_| "http://127.0.0.1:3000".into()))?;
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(1))
        .timeout(Duration::from_secs(3))
        .build()
        .context("导入客户端初始化失败")?;
    let bridge = Bridge {
        shop,
        key: hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes()),
        url,
        auth,
        client,
    };
    let app = Router::new()
        .route(ROUTE, post(webhook))
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .with_state(Arc::new(bridge));
    let listener = tokio::net::TcpListener::bind(bind)
        .await
        .context("Shopify 桥监听失败")?;
    println!("QCOPC Shopify · http://{}{ROUTE}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shop_and_server_must_be_canonical() {
        for bad in [
            "",
            "myshopify.com",
            "example.com",
            "-sample.myshopify.com",
            "a.b.myshopify.com",
        ] {
            assert!(shop_label(bad).is_none());
        }
        for bad in [
            "http://example.org",
            "https://someone@example.org",
            "https://example.org/path",
            "https://example.org/?extra",
        ] {
            assert!(import_url(bad).is_err());
        }
        assert_eq!(
            import_url("http://127.0.0.1:3000").unwrap().path(),
            "/api/erp/import"
        );
        assert!(import_url("https://workspace.example.org/").is_ok());
    }

    #[test]
    fn large_order_ids_and_shop_names_fit_inventory_keys() {
        let order = Order {
            id: u64::MAX,
            order_number: Some(u64::MAX),
            test: false,
            cancelled_at: None,
            line_items: vec![Line {
                sku: "产品-A".into(),
                qty: 1,
            }],
        };
        let data = project(order, &format!("{}.myshopify.com", "d".repeat(63))).unwrap();
        assert!(data.number.len() <= 64);
        assert!(data.request_id.len() <= 128);
    }
}
