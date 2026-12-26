//! Optional loopback-only social publisher and operator inbox.
use anyhow::Result;
use axum::{
    extract::{rejection::JsonRejection, DefaultBodyLimit, Request, State},
    http::{header, StatusCode},
    middleware::{self, Next},
    response::{Html, IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use qcopc::content::{inspect, Draft};
use reqwest::Client;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    env,
    path::PathBuf,
    sync::Arc,
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use subtle::ConstantTimeEq;
use uuid::Uuid;
#[path = "social/config.rs"]
mod config;
#[path = "social/inbox.rs"]
mod inbox;
#[path = "social/providers.rs"]
mod providers;
#[path = "social/store.rs"]
mod store;
#[path = "social/wechat.rs"]
mod wechat;
use config::Config;
use providers::Media;
use store::{Message, Store};

type Http<T> = Result<T, StatusCode>;
type Input<T> = Result<Json<T>, JsonRejection>;
const BAD: StatusCode = StatusCode::BAD_REQUEST;
const UPSTREAM: StatusCode = StatusCode::BAD_GATEWAY;

struct Bridge {
    cfg: Config,
    db: Store,
    client: Client,
    control_client: Option<Client>,
    sync_lock: tokio::sync::Mutex<()>,
    last_sync: tokio::sync::RwLock<Value>,
    started: i64,
}
fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    job_id: String,
    platform: String,
    product: String,
    draft: Draft,
    media: Option<Media>,
}

async fn publish(
    State(s): State<Arc<Bridge>>,
    headers: axum::http::HeaderMap,
    input: Input<Job>,
) -> Http<Json<Value>> {
    let Json(job) = input.map_err(|_| BAD)?;
    let key = &job.job_id;
    let uuid = Uuid::parse_str(key).map_err(|_| BAD)?;
    let scope = s.cfg.scope(&job.platform).ok_or(BAD)?;
    if headers.get_all("x-qcopc-scope").iter().count() != 1
        || headers.get("x-qcopc-scope").and_then(|v| v.to_str().ok()) != Some(scope.as_str())
    {
        return Err(StatusCode::PRECONDITION_FAILED);
    }
    if uuid.is_nil()
        || uuid.to_string() != *key
        || headers.get_all("Idempotency-Key").iter().count() != 1
        || headers.get("Idempotency-Key").and_then(|v| v.to_str().ok()) != Some(key)
        || job.product.trim().is_empty()
        || job.product.chars().count() > 80
        || !inspect(&job.platform, &job.draft).is_empty()
        || [
            &job.product,
            &job.draft.title,
            &job.draft.body,
            &job.draft.asset,
            &job.draft.kind,
            key,
        ]
        .iter()
        .any(|v| s.cfg.leaks(v))
    {
        return Err(BAD);
    }
    let file = match &job.media {
        Some(m) => Some(m.decode(&s.cfg).ok_or(BAD)?),
        None => None,
    };
    let payload = serde_json::to_vec(&job).map_err(|_| BAD)?;
    let receipt = if let Some(r) = s.db.reserve(key, &scope, &payload)? {
        r
    } else {
        let send = async {
            match job.platform.as_str() {
                "Telegram" => {
                    s.send_tg(s.cfg.tg.as_ref()?.channel, &job.draft.body, file, None)
                        .await
                }
                "Mastodon" => s.send_masto(key, &job.draft.body, file, None).await,
                _ => None,
            }
        };
        let r = tokio::time::timeout(Duration::from_secs(17), send)
            .await
            .ok()
            .flatten()
            .ok_or(UPSTREAM)?;
        s.db.confirm(key, &r)?;
        r
    };
    Ok(Json(json!({"published":true,"receipt_id":receipt})))
}

async fn protect(
    State(s): State<Arc<Bridge>>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let h = req.headers();
    let host = h
        .get(header::HOST)
        .and_then(|v| v.to_str().ok())
        .ok_or(BAD)?;
    if !host
        .parse::<axum::http::uri::Authority>()
        .is_ok_and(|v| matches!(v.host(), "localhost" | "127.0.0.1"))
        || h.get(header::ORIGIN)
            .is_some_and(|v| v.to_str().ok() != Some(&format!("http://{host}")))
    {
        return Err(StatusCode::FORBIDDEN);
    }
    match req.uri().path() {
        "/" | "/inbox.js" | "/inbox.css" => {}
        path => {
            let expected = if path == "/posts" {
                &s.cfg.token
            } else {
                s.cfg.owner.as_ref().ok_or(StatusCode::NOT_FOUND)?
            };
            let actual = h
                .get(header::AUTHORIZATION)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.strip_prefix("Bearer "))
                .unwrap_or_default();
            if h.get_all(header::AUTHORIZATION).iter().count() != 1
                || !bool::from(expected.as_bytes().ct_eq(actual.as_bytes()))
            {
                return Err(StatusCode::UNAUTHORIZED);
            }
        }
    }
    let mut response = next.run(req).await;
    let headers = response.headers_mut();
    headers.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    headers.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    headers.insert(header::CONTENT_SECURITY_POLICY,"default-src 'self'; base-uri 'none'; object-src 'none'; frame-ancestors 'none'; form-action 'self'".parse().unwrap());
    Ok(response)
}

async fn serve() -> Result<()> {
    let cfg = Config::load()?;
    let port = env::var("QCO_SOCIAL_PORT")
        .unwrap_or_else(|_| "3912".into())
        .parse::<u16>()?;
    let dir = PathBuf::from(env::var_os("QCO_DATA_DIR").unwrap_or_else(|| "data".into()));
    std::fs::create_dir_all(&dir)?;
    let db = Store::open(rusqlite::Connection::open(dir.join("social.sqlite"))?)?;
    let client = Client::builder()
        .https_only(!cfg!(test))
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .retry(reqwest::retry::never())
        .connect_timeout(Duration::from_secs(4))
        .timeout(Duration::from_secs(12))
        .build()?;
    // A separate client keeps HTTPS-only enforcement on the provider transport.
    let control_client = if cfg.control_port.is_some() {
        Some(
            Client::builder()
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .retry(reqwest::retry::never())
                .timeout(Duration::from_secs(2))
                .build()?,
        )
    } else {
        None
    };
    let bridge = Arc::new(Bridge {
        cfg,
        db,
        client,
        control_client,
        sync_lock: Default::default(),
        last_sync: Default::default(),
        started: now(),
    });
    let listener = tokio::net::TcpListener::bind(("127.0.0.1", port)).await?;
    let app = Router::new()
        .route("/", get(async || Html(include_str!("social/inbox.html"))))
        .route(
            "/inbox.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("social/inbox.js"),
                )
                    .into_response()
            }),
        )
        .route(
            "/inbox.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("social/inbox.css"),
                )
                    .into_response()
            }),
        )
        .route(
            "/posts",
            post(publish).layer(DefaultBodyLimit::max(12 * 1024 * 1024)),
        )
        .route("/wechat/drafts", post(wechat::create))
        .route("/inbox", get(inbox::list))
        .route("/sync", post(inbox::sync))
        .route("/inbox/{id}/reply", post(inbox::reply))
        .layer(DefaultBodyLimit::max(32 * 1024))
        .layer(middleware::from_fn_with_state(bridge.clone(), protect))
        .with_state(bridge.clone());
    if let Some(seconds) = bridge.cfg.interval {
        tokio::spawn(async move {
            loop {
                let _ = bridge.refresh().await;
                tokio::time::sleep(Duration::from_secs(seconds)).await;
            }
        });
    }
    println!("QCOPC 社交渠道桥 · http://{}", listener.local_addr()?);
    axum::serve(listener, app).await?;
    Ok(())
}
#[tokio::main]
async fn main() -> Result<()> {
    serve().await
}

// The integration harness injects a loopback provider only in this test binary.
#[cfg(test)]
#[tokio::test]
async fn local_test_server() {
    if env::var_os("QCO_TEST_SOCIAL_PORT").is_some() {
        serve().await.unwrap()
    }
}
