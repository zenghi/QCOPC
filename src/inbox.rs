//! The owner can query a local qcopc-social bridge. Inbox data never enters the
//! scheduler, state snapshots, event log, model context or local database.
use crate::{content::contains_private, engine::Engine};
use axum::{
    extract::{rejection::JsonRejection, OriginalUri, Path, State},
    http::{header, HeaderMap, Method, StatusCode},
    routing::{get, post},
    Extension, Json, Router,
};
use reqwest::{Client, RequestBuilder};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use serde_json::{json, Value};
use std::{env, sync::Arc, time::Duration};
use subtle::ConstantTimeEq;
use uuid::Uuid;

type Failure = (StatusCode, Json<Value>);
type Reply = Result<Json<Value>, Failure>;
type Local = Extension<Arc<Option<Gateway>>>;
type Input<T> = Result<Json<T>, JsonRejection>;

fn fail(status: StatusCode, text: &str) -> Failure {
    (status, Json(json!({"error":text})))
}
fn invalid() -> Failure {
    fail(
        StatusCode::BAD_REQUEST,
        "请检查收件箱请求、内容长度及隐私信息。",
    )
}
fn unavailable() -> Failure {
    fail(
        StatusCode::BAD_GATEWAY,
        "无法确认渠道桥结果，请检查本机服务。已发出的回复请先到平台核实。",
    )
}

struct Credentials {
    owner: String,
    inbox: String,
    port: u16,
}
impl Credentials {
    fn read() -> Option<Self> {
        let owner = env::var("QCO_TOKEN").ok()?;
        let inbox = env::var("QCO_SOCIAL_INBOX_TOKEN").ok()?;
        let port = match env::var_os("QCO_SOCIAL_PORT") {
            None => 3912,
            Some(raw) => raw.to_str()?.parse::<u16>().ok()?,
        };
        if port == 0
            || owner == inbox
            || [&owner, &inbox]
                .iter()
                .any(|k| k.len() < 32 || !k.bytes().all(|b| b.is_ascii_graphic()))
        {
            return None;
        }
        Some(Self { owner, inbox, port })
    }
}

pub fn enabled() -> bool {
    Credentials::read().is_some()
}

struct Gateway {
    keys: Credentials,
    client: Client,
}
impl Gateway {
    fn new() -> Option<Self> {
        let keys = Credentials::read()?;
        let client = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(2))
            .timeout(Duration::from_secs(14))
            .build()
            .ok()?;
        Some(Self { keys, client })
    }
    fn authorize<'a>(
        local: &'a Local,
        headers: &HeaderMap,
        uri: &OriginalUri,
    ) -> Result<&'a Self, Failure> {
        let this = local.0.as_ref().as_ref().ok_or_else(|| {
            fail(
                StatusCode::SERVICE_UNAVAILABLE,
                "尚未接入渠道收件箱。请先配置老板令牌和独立收件箱令牌，再启动本机渠道桥。",
            )
        })?;
        let bearer = headers
            .get(header::AUTHORIZATION)
            .and_then(|h| h.to_str().ok())
            .and_then(|h| h.strip_prefix("Bearer "))
            .unwrap_or_default();
        if headers.get_all(header::AUTHORIZATION).iter().count() != 1
            || !bool::from(this.keys.owner.as_bytes().ct_eq(bearer.as_bytes()))
        {
            return Err(fail(StatusCode::UNAUTHORIZED, "请使用老板令牌登录。"));
        }
        if uri.query().is_some() || uri.path().contains('%') {
            return Err(invalid());
        }
        Ok(this)
    }
    fn private(&self, engine: &Engine, text: &str) -> bool {
        text.contains(&self.keys.owner)
            || text.contains(&self.keys.inbox)
            || contains_private(text)
            || engine.bridges.sensitive(&json!(text))
    }
    // Never forward the user's headers, URI, body, method or cookies. The only
    // variable path components are a parsed page number and a canonical UUID.
    fn base(&self) -> String {
        format!("http://127.0.0.1:{}", self.keys.port)
    }
    async fn send<T: DeserializeOwned>(
        &self,
        req: RequestBuilder,
        limit: usize,
    ) -> Result<T, Failure> {
        let mut resp = req
            .bearer_auth(&self.keys.inbox)
            .send()
            .await
            .map_err(|_| unavailable())?;
        match resp.status() {
            StatusCode::OK => {}
            StatusCode::CONFLICT => {
                return Err(fail(
                    StatusCode::CONFLICT,
                    "操作正在执行或已处理。请刷新记录并核实。",
                ))
            }
            StatusCode::BAD_REQUEST => return Err(invalid()),
            _ => return Err(unavailable()),
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(|_| unavailable())? {
            if bytes.len() + chunk.len() > limit {
                return Err(unavailable());
            }
            bytes.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&bytes).map_err(|_| unavailable())
    }
}
fn allowed(engine: &Engine) -> Result<(), Failure> {
    if engine.store.read(|l| l.paused) {
        return Err(fail(
            StatusCode::CONFLICT,
            "全局暂停期间只能查看消息。独立渠道桥的后台同步和自动回复仍可能运行。",
        ));
    }
    Ok(())
}
fn uuid(value: &str) -> bool {
    Uuid::parse_str(value).is_ok_and(|id| id.get_version_num() == 4 && id.to_string() == value)
}

// Project only known fields. Never expose chat IDs, receipt numbers, backend
// diagnostics or a reflected credential, even if a local service misbehaves.
#[derive(Deserialize, Serialize)]
struct Summary {
    at: i64,
    #[serde(rename = "Telegram", skip_serializing_if = "Option::is_none")]
    telegram: Option<Changes>,
    #[serde(rename = "Mastodon", skip_serializing_if = "Option::is_none")]
    mastodon: Option<Changes>,
}
#[derive(Deserialize, Serialize, Default)]
#[serde(default)]
struct Changes {
    added: u32,
    answered: u32,
    unconfirmed: u32,
    failed: bool,
}

#[derive(Deserialize)]
struct Inbox {
    items: Vec<Item>,
    last_sync: Option<Summary>,
    interval: Option<u64>,
    auto_reply: bool,
}
#[derive(Deserialize, Serialize)]
struct Item {
    id: String,
    platform: String,
    kind: String,
    sender: String,
    text: String,
    sent_at: i64,
    reply_status: String,
}
async fn list(
    State(engine): State<Engine>,
    local: Local,
    headers: HeaderMap,
    uri: OriginalUri,
    method: Method,
) -> Reply {
    let gw = Gateway::authorize(&local, &headers, &uri)?;
    if method != Method::GET {
        return Err(invalid());
    }
    let page = if uri.path() == "/api/inbox" {
        0
    } else {
        let raw = uri
            .path()
            .strip_prefix("/api/inbox/page/")
            .ok_or_else(invalid)?;
        let n = raw.parse::<u32>().map_err(|_| invalid())?;
        if n > 99999 || n.to_string() != raw {
            return Err(invalid());
        }
        n
    };
    let req = gw
        .client
        .get(format!("{}/inbox", gw.base()))
        .query(&[("page", page)]);
    let mut result: Inbox = gw.send(req, 3 * 1024 * 1024).await?;
    if result.items.len() > 50 {
        return Err(unavailable());
    }
    for item in &mut result.items {
        if !uuid(&item.id)
            || engine.bridges.sensitive(&json!(item.id))
            || item.id.contains(&gw.keys.owner)
            || item.id.contains(&gw.keys.inbox)
            || !matches!(item.platform.as_str(), "Telegram" | "Mastodon")
            || !matches!(item.kind.as_str(), "提及" | "私信" | "讨论组" | "评论")
            || !matches!(item.reply_status.as_str(), "open" | "unknown" | "sent")
            || item.text.len() > 32768
            || item.sender.len() > 512
        {
            return Err(unavailable());
        }
        // Use a short sender hint and a message suffix to disambiguate without
        // putting full usernames, phone numbers or federated addresses on screen.
        let name = item
            .sender
            .trim_start_matches('@')
            .split('@')
            .next()
            .unwrap_or_default();
        let hint = if name.chars().count() >= 3
            && !gw.private(&engine, name)
            && name.chars().all(|c| c.is_alphanumeric() || c == '_')
            && !name.chars().all(|c| c.is_numeric())
        {
            format!("{}…", name.chars().take(2).collect::<String>())
        } else {
            "用户".into()
        };
        item.sender = format!("{hint} · {}", &item.id[..6]);
        if gw.private(&engine, &item.text) {
            item.text = "正文可能包含敏感信息，已隐藏。请在独立收件箱核实。".into();
            item.reply_status = "hidden".into();
        }
    }
    Ok(Json(
        json!({"items":result.items,"last_sync":result.last_sync,"auto_reply":result.auto_reply,
        "interval":result.interval,"paused":engine.store.read(|l|l.paused),"page":page}),
    ))
}

async fn sync(
    State(engine): State<Engine>,
    local: Local,
    headers: HeaderMap,
    uri: OriginalUri,
    input: Input<Value>,
) -> Reply {
    let gw = Gateway::authorize(&local, &headers, &uri)?;
    if input.map_err(|_| invalid())?.0 != json!({}) {
        return Err(invalid());
    }
    allowed(&engine)?;
    let req = gw
        .client
        .post(format!("{}/sync", gw.base()))
        .json(&json!({}));
    let result: Summary = gw.send(req, 8192).await?;
    Ok(Json(json!(result)))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Answer {
    text: String,
}
#[derive(Deserialize)]
struct Sent {
    replied: bool,
}

async fn reply(
    State(engine): State<Engine>,
    local: Local,
    headers: HeaderMap,
    uri: OriginalUri,
    Path(id): Path<String>,
    input: Input<Answer>,
) -> Reply {
    let gw = Gateway::authorize(&local, &headers, &uri)?;
    let text = input.map_err(|_| invalid())?.0.text;
    if !uuid(&id)
        || text.trim().is_empty()
        || text.chars().count() > 500
        || gw.private(&engine, &text)
    {
        return Err(invalid());
    }
    allowed(&engine)?;
    let req = gw
        .client
        .post(format!("{}/inbox/{id}/reply", gw.base()))
        .json(&json!({"text":text}));
    let sent: Sent = gw.send(req, 4096).await?;
    if !sent.replied {
        return Err(unavailable());
    }
    Ok(Json(json!({"replied":true})))
}

pub fn routes() -> Router<Engine> {
    Router::new()
        .route("/api/inbox", get(list))
        .route("/api/inbox/page/{page}", get(list))
        .route("/api/inbox/sync", post(sync))
        .route("/api/inbox/{id}/reply", post(reply))
        .layer(Extension(Arc::new(Gateway::new())))
}
