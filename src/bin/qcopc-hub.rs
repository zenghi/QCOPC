//! Single-host tenant gateway. Only the TLS ingress should reach the listener.
//! Each tenant uses a separately authenticated QCOPC process and data directory.
#[path = "hub/billing.rs"]
mod billing;
#[path = "hub/config.rs"]
mod config;

use anyhow::{ensure, Result};
use axum::{
    body::{to_bytes, Body, Bytes},
    extract::{Request, State},
    http::{header, HeaderMap, HeaderValue, Method, StatusCode},
    response::{IntoResponse, Response},
    Json, Router,
};
use billing::Ledger;
use config::{Configured, Tenant};
use reqwest::Client;
use serde_json::{json, Value};
use std::{
    env,
    net::{Ipv4Addr, SocketAddrV4},
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use tokio::time::{interval, MissedTickBehavior};
use uuid::Uuid;

const GATEWAY: StatusCode = StatusCode::BAD_GATEWAY;
const MAX_JSON: usize = 32 * 1024 * 1024;
struct Hub {
    config: Configured,
    ledger: Ledger,
    client: Client,
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

fn header_once<'a>(headers: &'a HeaderMap, key: &str) -> Option<&'a str> {
    let mut all = headers.get_all(key).iter();
    let value = all.next()?.to_str().ok()?;
    all.next().is_none().then_some(value)
}

fn authenticated(h: &HeaderMap, tenant: &Tenant) -> bool {
    header_once(h, "authorization")
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|token| bool::from(token.as_bytes().ct_eq(tenant.token.as_bytes())))
}

fn asset(path: &str) -> bool {
    path.strip_prefix("/api/fleet/assets/")
        .is_some_and(|id| Uuid::parse_str(id).is_ok())
}

// No URL passed by the user is resolved or joined. Only known root-relative API
// paths with canonical path segments can reach a fixed loopback port.
fn owner_route(method: &Method, path: &str) -> bool {
    if let Some(name) = path.strip_prefix("/api/fleet/nodes/") {
        // One percent-decoded name only. Never permit path traversal or nested URLs.
        if method != Method::POST
            || name.is_empty()
            || name.len() > 480
            || !name
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"%._-".contains(&c))
        {
            return false;
        }
        let Some((name, _)) = url::form_urlencoded::parse(name.as_bytes()).next() else {
            return false;
        };
        return !matches!(name.as_ref(), "." | "..")
            && name.chars().count() <= 40
            && name
                .chars()
                .all(|c| c.is_alphanumeric() || "._-".contains(c));
    }
    if !path.starts_with("/api/")
        || !path[5..].split('/').all(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
        })
    {
        return false;
    }
    let is_get = method == Method::GET;
    let is_post = method == Method::POST;
    if !is_get && !is_post {
        return false;
    }
    let parts = path[5..].split('/').collect::<Vec<_>>();
    match parts.as_slice() {
        ["state"] | ["inbox"] | ["referrals"] => is_get,
        ["referrals", "import"] => is_post,
        ["inbox", "sync"] => is_post,
        ["inbox", "page", page] => {
            is_get && page.len() <= 5 && page.bytes().all(|b| b.is_ascii_digit())
        }
        ["inbox", id, "reply"] => is_post && Uuid::parse_str(id).is_ok(),
        ["pause" | "goals" | "assignments"] => is_post,
        ["assignments", id, "pause" | "retry"]
        | ["goals", id, "pause" | "stock" | "order"]
        | ["jobs", id, "draft" | "resolve"] => is_post && Uuid::parse_str(id).is_ok(),
        ["erp", "items" | "adjust" | "orders" | "purchases"] => is_post,
        ["erp", "orders", id, "ship" | "cancel"]
        | ["erp", "purchases", id, "receive" | "cancel"]
        | ["fleet", "retry", id] => is_post && Uuid::parse_str(id).is_ok(),
        ["fleet", "upload"] => is_post,
        ["fleet", "assets", ..] => is_get && asset(path),
        _ => false,
    }
}

fn static_asset(path: &str) -> Option<(&'static str, &'static [u8])> {
    let js = "text/javascript; charset=utf-8";
    let css = "text/css; charset=utf-8";
    Some(match path {
        "/" => (
            "text/html; charset=utf-8",
            include_bytes!("../../web/index.html"),
        ),
        "/app.js" => (js, include_bytes!("../../web/app.js")),
        "/inbox.js" => (js, include_bytes!("../../web/inbox.js")),
        "/erp.js" => (js, include_bytes!("../../web/erp.js")),
        "/fleet.js" => (js, include_bytes!("../../web/fleet.js")),
        "/style.css" => (css, include_bytes!("../../web/style.css")),
        "/erp.css" => (css, include_bytes!("../../web/erp.css")),
        "/fleet.css" => (css, include_bytes!("../../web/fleet.css")),
        "/orbit.svg" => ("image/svg+xml", include_bytes!("../../web/orbit.svg")),
        _ => return None,
    })
}

fn has_secret(data: &Value, tenant: &Tenant) -> bool {
    let matches = |v: &str| v.contains(&tenant.token) || v.contains(&tenant.backend_token);
    match data {
        Value::String(s) => matches(s),
        Value::Object(fields) => fields
            .iter()
            .any(|(s, v)| matches(s) || has_secret(v, tenant)),
        Value::Array(values) => values.iter().any(|v| has_secret(v, tenant)),
        _ => false,
    }
}

async fn receive(request: Request, limit: usize) -> Result<Bytes, StatusCode> {
    if !header_once(request.headers(), "content-type").is_some_and(|s| {
        s.split(';')
            .next()
            .is_some_and(|ty| ty.trim().eq_ignore_ascii_case("application/json"))
    }) {
        return Err(StatusCode::UNSUPPORTED_MEDIA_TYPE);
    }
    to_bytes(request.into_body(), limit)
        .await
        .map_err(|_| StatusCode::PAYLOAD_TOO_LARGE)
}

async fn bounded(
    mut response: reqwest::Response,
    limit: usize,
    oversized: StatusCode,
) -> Result<Vec<u8>, StatusCode> {
    if response.content_length().is_some_and(|n| n > limit as u64) {
        return Err(oversized);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| GATEWAY)? {
        if chunk.len() > limit - bytes.len() {
            return Err(oversized);
        }
        bytes.extend_from_slice(&chunk);
    }
    Ok(bytes)
}

impl Hub {
    // Never send a backend credential to a service accidentally launched in
    // anonymous local mode. This check applies to background requests too.
    async fn checked_backend(&self, tenant: &Tenant) -> Result<String, StatusCode> {
        let base = format!("http://127.0.0.1:{}", tenant.port);
        let probe = self
            .client
            .get(format!("{base}/api/state"))
            .send()
            .await
            .map_err(|_| GATEWAY)?;
        if probe.status() != StatusCode::UNAUTHORIZED {
            return Err(GATEWAY);
        }
        Ok(base)
    }

    // A dedicated one-way operation. Never expose the backend's full snapshot
    // or forward caller-supplied JSON when bypassing the subscription gate.
    async fn emergency_pause(&self, tenant: &Tenant, automatic: bool) -> Result<(), StatusCode> {
        let base = self.checked_backend(tenant).await?;
        // A renewal may have arrived while the backend was being probed.
        if automatic && self.ledger.state(tenant)?.0 {
            return Ok(());
        }
        let response = self
            .client
            .post(format!("{base}/api/emergency-pause"))
            .bearer_auth(&tenant.backend_token)
            .json(&json!({}))
            .send()
            .await
            .map_err(|_| GATEWAY)?;
        if response.status() != StatusCode::OK {
            return Err(GATEWAY);
        }
        let raw = bounded(response, 4096, GATEWAY).await?;
        let value: Value = serde_json::from_slice(&raw).map_err(|_| GATEWAY)?;
        if value["paused"] != true {
            return Err(GATEWAY);
        }
        Ok(())
    }

    // One timer per enterprise so an unreachable backend cannot hold up others.
    async fn watch_subscription(self: Arc<Self>, host: String) {
        let tenant = &self.config.tenants[&host];
        let mut timer = interval(Duration::from_secs(10));
        timer.set_missed_tick_behavior(MissedTickBehavior::Skip);
        let mut warned = false;
        loop {
            timer.tick().await;
            let result = match self.ledger.state(tenant) {
                Ok((true, _)) => Ok(()),
                Ok((false, _)) => self.emergency_pause(tenant, true).await,
                Err(status) => Err(status),
            };
            if result.is_err() && !warned {
                eprintln!(
                    "企业 {} 的订阅检查或自动暂停失败，请核对后端调度状态。网关将继续检查。",
                    tenant.id
                );
            }
            warned = result.is_err();
        }
    }

    async fn process(&self, req: Request) -> Result<Response, StatusCode> {
        let h = req.headers();
        let authority = header_once(h, "host").ok_or(StatusCode::MISDIRECTED_REQUEST)?;
        let host = match authority.split_once(':') {
            Some((name, port)) if port.parse::<u16>().is_ok() => name,
            Some(_) => return Err(StatusCode::MISDIRECTED_REQUEST),
            None => authority,
        }
        .to_ascii_lowercase();
        if h.contains_key("origin")
            && header_once(h, "origin") != Some(&format!("https://{authority}"))
        {
            return Err(StatusCode::FORBIDDEN);
        }
        let uri = req.uri();
        if uri.query().is_some() || uri.authority().is_some() || uri.scheme().is_some() {
            return Err(StatusCode::BAD_REQUEST);
        }
        let path = uri.path().to_owned();
        let method = req.method().clone();
        if self.config.stripe.as_ref().is_some_and(|s| s.host == host) {
            if method != Method::POST || path != "/billing/stripe" {
                return Err(StatusCode::NOT_FOUND);
            }
            let signature = header_once(h, "stripe-signature")
                .ok_or(StatusCode::BAD_REQUEST)?
                .to_owned();
            let raw = receive(req, 512 * 1024).await?;
            let action = self.ledger.webhook(&self.config, &signature, &raw)?;
            return Ok(Json(json!({"received":true,"action":action})).into_response());
        }
        let tenant = self
            .config
            .tenants
            .get(&host)
            .ok_or(StatusCode::MISDIRECTED_REQUEST)?;
        if let Some((mime, bytes)) = static_asset(&path) {
            if method != Method::GET {
                return Err(StatusCode::METHOD_NOT_ALLOWED);
            }
            return Ok(([(header::CONTENT_TYPE, mime)], bytes).into_response());
        }
        if !authenticated(h, tenant) {
            return Err(StatusCode::UNAUTHORIZED);
        }
        if path == "/api/emergency-pause" && method == Method::POST {
            let body = receive(req, 1024).await?;
            if serde_json::from_slice::<Value>(&body).ok() != Some(json!({})) {
                return Err(StatusCode::BAD_REQUEST);
            }
            self.emergency_pause(tenant, false).await?;
            return Ok(Json(json!({"paused":true})).into_response());
        }
        let (allowed, summary) = self.ledger.state(tenant)?;
        if path == "/api/subscription" && method == Method::GET {
            return Ok(Json(summary).into_response());
        }
        if !owner_route(&method, &path) {
            return Err(StatusCode::NOT_FOUND);
        }
        if !allowed {
            return Err(StatusCode::PAYMENT_REQUIRED);
        }
        let body = if method == Method::POST {
            let limit = if path == "/api/fleet/upload" {
                3 * 1024 * 1024
            } else {
                64 * 1024
            };
            let bytes = receive(req, limit).await?;
            let value: Value =
                serde_json::from_slice(&bytes).map_err(|_| StatusCode::BAD_REQUEST)?;
            if has_secret(&value, tenant) {
                return Err(StatusCode::BAD_REQUEST);
            }
            Some(value)
        } else {
            None
        };
        let base = self.checked_backend(tenant).await?;
        // A slow upload or probe may cross the subscription deadline.
        if !self.ledger.state(tenant)?.0 {
            return Err(StatusCode::PAYMENT_REQUIRED);
        }
        let mut request = self
            .client
            .request(method, format!("{base}{path}"))
            .bearer_auth(&tenant.backend_token);
        if let Some(data) = body {
            request = request.json(&data);
        }
        let resp = request.send().await.map_err(|_| GATEWAY)?;
        let status = resp.status();
        if status == StatusCode::NOT_FOUND {
            return Err(status);
        }
        if !matches!(
            status,
            StatusCode::OK
                | StatusCode::BAD_REQUEST
                | StatusCode::CONFLICT
                | StatusCode::UNPROCESSABLE_ENTITY
        ) {
            return Err(GATEWAY);
        }
        if asset(&path) && status == StatusCode::OK {
            let mime = match header_once(resp.headers(), "content-type") {
                Some("image/png") => "image/png",
                Some("video/mp4") => "video/mp4",
                _ => return Err(GATEWAY),
            };
            return Ok((
                [
                    (header::CONTENT_TYPE, mime),
                    (header::CONTENT_DISPOSITION, "attachment"),
                ],
                bounded(resp, 8 * 1024 * 1024, GATEWAY).await?,
            )
                .into_response());
        }
        let raw = bounded(resp, MAX_JSON, StatusCode::INSUFFICIENT_STORAGE).await?;
        let mut value: Value = serde_json::from_slice(&raw).map_err(|_| GATEWAY)?;
        // The tenant gateway never forwards node credentials or invitations.
        if let Some(fleet) = value.get_mut("fleet").and_then(Value::as_object_mut) {
            fleet.insert("pairing".into(), Value::Bool(false));
        }
        if !value.is_object() || has_secret(&value, tenant) {
            return Err(GATEWAY);
        }
        Ok((status, Json(value)).into_response())
    }
}

async fn gateway(State(hub): State<Arc<Hub>>, request: Request<Body>) -> Response {
    let mut response = hub.process(request).await.unwrap_or_else(|code| {
        let msg = match code {
            StatusCode::UNAUTHORIZED => "请输入有效的企业登录令牌",
            StatusCode::PAYMENT_REQUIRED => "企业订阅未生效或已到期，请联系管理员",
            StatusCode::MISDIRECTED_REQUEST => "域名未配置",
            StatusCode::INSUFFICIENT_STORAGE => {
                "企业数据响应超过网关 32 MiB 上限。请先核对上次操作结果，避免重复提交，并联系管理员归档历史数据。仍可使用紧急暂停。"
            }
            StatusCode::BAD_GATEWAY | StatusCode::SERVICE_UNAVAILABLE => {
                "服务暂不可用，请先核对上次操作结果"
            }
            _ => "请求未获允许或格式无效",
        };
        (code, Json(json!({"error":msg}))).into_response()
    });
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    headers.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    headers.insert(header::CONTENT_SECURITY_POLICY,HeaderValue::from_static(
        "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'self'"));
    response
}

#[tokio::main]
async fn main() -> Result<()> {
    let bind: SocketAddrV4 = env::var("QCO_HUB_BIND")
        .unwrap_or_else(|_| "127.0.0.1:3900".into())
        .parse()?;
    ensure!(
        bind.ip() == &Ipv4Addr::LOCALHOST,
        "网关只允许监听 127.0.0.1，请使用 HTTPS 入口"
    );
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let bound = listener.local_addr()?;
    let config = Configured::load(bound.port())?;
    let dir = PathBuf::from(env::var_os("QCO_HUB_DATA_DIR").unwrap_or_else(|| "hub-data".into()));
    std::fs::create_dir_all(&dir)?;
    let ledger = Ledger::open(&dir.join("hub.sqlite"))?;
    let client = Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(2))
        .timeout(Duration::from_secs(12))
        .build()?;
    let hub = Arc::new(Hub {
        config,
        ledger,
        client,
    });
    for host in hub.config.tenants.keys() {
        tokio::spawn(hub.clone().watch_subscription(host.clone()));
    }
    let app = Router::new().fallback(gateway).with_state(hub);
    println!("QCOPC hub · http://{bound}");
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn owner_routes_exclude_machine_and_import_paths() {
        for path in [
            "/api/worker/claim",
            "/api/node/claim",
            "/api/erp/import",
            "/api/erp/import/anything",
            "/api/erp/../node",
            "/api/erp/%69mport",
            "/api/fleet/nodes/%2e%2e",
            "/api/fleet/nodes/%2Fapi%2Fworker",
            "//example.org",
        ] {
            assert!(!owner_route(&Method::POST, path));
        }
        for path in [
            "/api/erp/orders",
            "/api/referrals/import",
            "/api/fleet/nodes/%E7%94%B2.01",
            "/api/goals",
        ] {
            assert!(owner_route(&Method::POST, path));
        }
        assert!(owner_route(
            &Method::GET,
            "/api/fleet/assets/e4998205-c252-4a9d-b4e8-a311f1153cb6"
        ));
        assert!(owner_route(&Method::GET, "/api/referrals"));
        assert!(!owner_route(&Method::GET, "/api/referrals/import"));
    }
}
