//! Optional single-account X text bridge. No configurable upstream or background retries.
//! One committed row means one attempt, even if the process dies before receiving a reply.
use anyhow::{anyhow, ensure, Result};
use axum::{
    extract::{rejection::JsonRejection, DefaultBodyLimit, State},
    http::{header::AUTHORIZATION, HeaderMap, StatusCode},
    routing::post,
    Json, Router,
};
use qcopc::content::{inspect, Draft};
use reqwest::Client;
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    env,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};
use subtle::ConstantTimeEq;
use uuid::Uuid;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Job {
    job_id: String,
    platform: String,
    product: String,
    draft: Draft,
}

#[derive(Deserialize)]
struct Created {
    data: PostId,
    errors: Option<Vec<Value>>,
}

#[derive(Deserialize)]
struct PostId {
    id: String,
}

struct Bridge {
    db: Mutex<Connection>,
    token: String,
    user_token: String,
    client: Client,
    #[cfg(test)]
    mock_url: String,
}

type HttpResult<T> = Result<T, StatusCode>;

impl Bridge {
    fn new(db: Connection, token: String, user_token: String) -> Result<Self> {
        ensure!(
            token.len() >= 32 && token.bytes().all(|b| b.is_ascii_graphic()),
            "QCO_PUBLISH_TOKEN 至少需要 32 个随机可见 ASCII 字符"
        );
        ensure!(
            !user_token.is_empty()
                && user_token != token
                && user_token.bytes().all(|b| b.is_ascii_graphic()),
            "请单独配置有效的 QCO_X_USER_TOKEN"
        );
        db.busy_timeout(Duration::from_secs(1))?;
        db.execute_batch(
            "PRAGMA journal_mode = WAL;
             PRAGMA synchronous = FULL;
             CREATE TABLE IF NOT EXISTS x_posts (
                 job_id TEXT NOT NULL PRIMARY KEY,
                 payload TEXT NOT NULL,
                 created_at INTEGER NOT NULL DEFAULT (unixepoch()),
                 receipt_id TEXT UNIQUE
             );",
        )?;
        let client = Client::builder()
            .https_only(!cfg!(test))
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(13))
            .build()
            .map_err(|_| anyhow!("发布客户端初始化失败"))?;
        Ok(Self {
            db: Mutex::new(db),
            token,
            user_token,
            client,
            #[cfg(test)]
            mock_url: String::new(),
        })
    }

    // An autocommitted insert reserves the only attempt. Never hold a DB lock over HTTP.
    fn reserve(&self, job_id: &str, payload: &str) -> HttpResult<Option<String>> {
        let db = self
            .db
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        let inserted = db
            .execute(
                "INSERT INTO x_posts(job_id,payload) VALUES (?1,?2) ON CONFLICT(job_id) DO NOTHING",
                params![job_id, payload],
            )
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if inserted == 1 {
            return Ok(None);
        }
        let (same, receipt): (bool, Option<String>) = db
            .query_row(
                "SELECT payload=?2,receipt_id FROM x_posts WHERE job_id=?1",
                params![job_id, payload],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        if !same {
            return Err(StatusCode::CONFLICT);
        }
        // A NULL receipt covers both in-flight and unknown operations.
        receipt.map(Some).ok_or(StatusCode::CONFLICT)
    }

    fn confirm(&self, job_id: &str, receipt: &str) -> HttpResult<()> {
        let db = self
            .db
            .lock()
            .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
        match db.execute(
            "UPDATE x_posts SET receipt_id=?2 WHERE job_id=?1 AND receipt_id IS NULL",
            params![job_id, receipt],
        ) {
            Ok(1) => Ok(()),
            _ => Err(StatusCode::INTERNAL_SERVER_ERROR),
        }
    }

    async fn account_matches(&self, expected: &str) -> bool {
        #[cfg(not(test))]
        let url = "https://api.x.com/2/users/me";
        #[cfg(test)]
        let url = self.mock_url.replace("/2/tweets", "/2/users/me");
        let Ok(mut r) = self
            .client
            .get(url)
            .bearer_auth(&self.user_token)
            .timeout(Duration::from_secs(4))
            .send()
            .await
        else {
            return false;
        };
        if r.status() != StatusCode::OK {
            return false;
        }
        let mut bytes = vec![];
        loop {
            match r.chunk().await {
                Ok(Some(c)) if bytes.len() + c.len() <= 65536 => bytes.extend_from_slice(&c),
                Ok(None) => break,
                _ => return false,
            }
        }
        serde_json::from_slice::<Value>(&bytes)
            .is_ok_and(|v| v["data"]["id"] == expected && v["errors"].is_null())
    }

    async fn send_once(&self, text: &str) -> Option<String> {
        #[cfg(not(test))]
        let url = "https://api.x.com/2/tweets";
        #[cfg(test)]
        let url = &self.mock_url;
        // Build a fresh request. Never forward the incoming headers or other job fields.
        let mut response = self
            .client
            .post(url)
            .bearer_auth(&self.user_token)
            .json(&json!({"text":text}))
            .send()
            .await
            .ok()?;
        if response.status() != StatusCode::CREATED {
            return None;
        }
        let mut buf = Vec::new();
        while let Some(chunk) = response.chunk().await.ok()? {
            if chunk.len() > 65536 - buf.len() {
                return None;
            }
            buf.extend_from_slice(&chunk);
        }
        let reply: Created = serde_json::from_slice(&buf).ok()?;
        let id = reply.data.id;
        if reply.errors.is_some_and(|errors| !errors.is_empty())
            || id.starts_with('0')
            || !id.bytes().all(|b| b.is_ascii_digit())
            || id.parse::<u64>().is_err()
            || id.contains(&self.user_token)
        {
            return None;
        }
        Some(id)
    }
}

async fn publish(
    State(bridge): State<Arc<Bridge>>,
    headers: HeaderMap,
    body: Result<Json<Job>, JsonRejection>,
) -> HttpResult<Json<Value>> {
    let bearer = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|h| h.strip_prefix("Bearer "))
        .unwrap_or_default();
    if headers.get_all(AUTHORIZATION).iter().count() != 1
        || !bool::from(bearer.as_bytes().ct_eq(bridge.token.as_bytes()))
    {
        return Err(StatusCode::UNAUTHORIZED);
    }
    let Json(job) = body.map_err(|_| StatusCode::BAD_REQUEST)?;
    let id = Uuid::parse_str(&job.job_id).map_err(|_| StatusCode::BAD_REQUEST)?;
    if job.platform != "X"
        || id.is_nil()
        || id.to_string() != job.job_id
        || headers.get_all("Idempotency-Key").iter().count() != 1
        || headers.get("Idempotency-Key").and_then(|v| v.to_str().ok()) != Some(&job.job_id)
        || job.product.trim().is_empty()
        || !inspect("X", &job.draft).is_empty()
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    // Compare the typed, canonical request. Never persist the incoming auth header.
    let account = headers
        .get("x-qcopc-scope")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("x:"))
        .filter(|v| !v.starts_with('0') && v.parse::<u64>().is_ok())
        .ok_or(StatusCode::PRECONDITION_FAILED)?;
    if headers.get_all("x-qcopc-scope").iter().count() != 1 {
        return Err(StatusCode::PRECONDITION_FAILED);
    }
    let payload = serde_json::to_string(&(account, &job)).map_err(|_| StatusCode::BAD_REQUEST)?;
    if [
        &job.product,
        &job.draft.body,
        &job.draft.title,
        &job.draft.kind,
        &job.draft.asset,
        &job.job_id,
    ]
    .into_iter()
    .any(|v| v.contains(&bridge.token) || v.contains(&bridge.user_token))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    let receipt = match bridge.reserve(&job.job_id, &payload)? {
        Some(existing) => existing,
        None => {
            if !bridge.account_matches(account).await {
                return Err(StatusCode::PRECONDITION_FAILED);
            }
            let id = bridge
                .send_once(&job.draft.body)
                .await
                .ok_or(StatusCode::BAD_GATEWAY)?;
            bridge.confirm(&job.job_id, &id)?;
            id
        }
    };
    Ok(Json(json!({"published":true, "receipt_id":receipt})))
}

fn routes(bridge: Bridge) -> Router {
    Router::new()
        .route("/posts", post(publish))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .with_state(Arc::new(bridge))
}

#[tokio::main]
async fn main() -> Result<()> {
    ensure!(
        env::var("QCO_X_ENABLE").as_deref() == Ok("1"),
        "X 实发默认关闭，使用前请阅读 docs/x.md"
    );
    let token = env::var("QCO_PUBLISH_TOKEN").map_err(|_| anyhow!("缺少 QCO_PUBLISH_TOKEN"))?;
    let user_token = env::var("QCO_X_USER_TOKEN").map_err(|_| anyhow!("缺少 QCO_X_USER_TOKEN"))?;
    let dir = PathBuf::from(env::var_os("QCO_DATA_DIR").unwrap_or_else(|| "data".into()));
    std::fs::create_dir_all(&dir)?;
    let db = Connection::open(dir.join("x-bridge.sqlite"))?;
    let app = routes(Bridge::new(db, token, user_token)?);
    let listener = tokio::net::TcpListener::bind("127.0.0.1:3911").await?;
    println!("X 文本实发桥已启用，仅监听 127.0.0.1:3911");
    axum::serve(listener, app).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{net::TcpListener, sync::mpsc};

    const TOKEN: &str = "test-local-token-32-characters-long";
    const USER: &str = "mock-X-user-credential";

    fn bridge() -> Bridge {
        Bridge::new(
            Connection::open_in_memory().unwrap(),
            TOKEN.into(),
            USER.into(),
        )
        .unwrap()
    }

    #[tokio::test]
    async fn pending_stays_reserved_and_changed_payload_conflicts() {
        let b = bridge();
        assert_eq!(b.reserve("id", "a"), Ok(None));
        assert_eq!(b.reserve("id", "a"), Err(StatusCode::CONFLICT));
        b.confirm("id", "1234").unwrap();
        assert_eq!(b.reserve("id", "a"), Ok(Some("1234".into())));
        assert_eq!(b.reserve("id", "b"), Err(StatusCode::CONFLICT));
        assert!(Bridge::new(
            Connection::open_in_memory().unwrap(),
            TOKEN.into(),
            TOKEN.into()
        )
        .is_err());
    }

    async fn serve(app: Router) -> String {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let root = format!("http://{}", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        root
    }

    #[tokio::test]
    async fn post_only_the_text_and_do_not_replay_success_or_ambiguity() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let fake = Router::new()
            .route(
                "/2/users/me",
                axum::routing::get(async || Json(json!({"data":{"id":"1111"}}))),
            )
            .route(
                "/2/tweets",
                post(move |headers: HeaderMap, Json(data): Json<Value>| {
                    let tx = tx.clone();
                    async move {
                        let status = if data["text"] == "wrong status" {
                            StatusCode::OK
                        } else {
                            StatusCode::CREATED
                        };
                        let reply = if data["text"] == "missing id" {
                            json!({"data":{}})
                        } else {
                            json!({"data":{"id":"1234"}})
                        };
                        tx.send((headers, data)).unwrap();
                        (status, Json(reply))
                    }
                }),
            );
        let mut b = bridge();
        b.mock_url = format!("{}/2/tweets", serve(fake).await);
        let url = format!("{}/posts", serve(routes(b)).await);
        let client = Client::builder().no_proxy().build().unwrap();
        let send = |key: &str, data: &Value, token: &str| {
            client
                .post(&url)
                .bearer_auth(token)
                .header("X-QCOPC-Scope", "x:1111")
                .header("Idempotency-Key", key)
                .json(data)
                .send()
        };
        let id = Uuid::new_v4().to_string();
        let mut job = json!({"platform":"X","job_id":id,"product":"sample",
            "draft":{"title":"private title","kind":"短帖","body":"hello","asset":"internal asset note"}});
        assert_eq!(
            send(&id, &job, "bad").await.unwrap().status(),
            StatusCode::UNAUTHORIZED
        );
        assert_eq!(
            send("other", &job, TOKEN).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        job["platform"] = json!("微博");
        assert_eq!(
            send(&id, &job, TOKEN).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        job["platform"] = json!("X");
        job["draft"]["body"] = json!(USER);
        assert_eq!(
            send(&id, &job, TOKEN).await.unwrap().status(),
            StatusCode::BAD_REQUEST
        );
        assert!(rx.is_empty());
        job["draft"]["body"] = json!("hello");
        let mut wrong = job.clone();
        wrong["job_id"] = json!(Uuid::new_v4().to_string());
        let bad_scope = client
            .post(&url)
            .bearer_auth(TOKEN)
            .header("X-QCOPC-Scope", "x:2222")
            .header("Idempotency-Key", wrong["job_id"].as_str().unwrap())
            .json(&wrong)
            .send()
            .await
            .unwrap();
        assert_eq!(bad_scope.status(), StatusCode::PRECONDITION_FAILED);
        assert!(rx.is_empty());
        for _ in 0..2 {
            let response = send(&id, &job, TOKEN).await.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.json::<Value>().await.unwrap(),
                json!({"published":true,"receipt_id":"1234"})
            );
        }
        let (headers, data) = rx.try_recv().unwrap();
        assert_eq!(headers[AUTHORIZATION], format!("Bearer {USER}"));
        assert!(!headers.contains_key("Idempotency-Key"));
        assert_eq!(data, json!({"text":"hello"}));
        assert!(rx.is_empty());
        for text in ["wrong status", "missing id"] {
            let id = Uuid::new_v4().to_string();
            job["job_id"] = json!(id);
            job["draft"]["body"] = json!(text);
            assert_eq!(
                send(&id, &job, TOKEN).await.unwrap().status(),
                StatusCode::BAD_GATEWAY
            );
            assert_eq!(
                send(&id, &job, TOKEN).await.unwrap().status(),
                StatusCode::CONFLICT
            );
            assert_eq!(rx.try_recv().unwrap().1, json!({"text":text}));
            assert!(rx.is_empty());
        }
    }
}
