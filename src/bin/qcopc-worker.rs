//! Pull-only worker. Its only operation is local, deterministic draft generation.
use anyhow::{anyhow, ensure, Result};
use qcopc::content::{generate, PLATFORMS};
use reqwest::{
    header::{HeaderMap, HeaderValue, AUTHORIZATION},
    Client, StatusCode,
};
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::{json, Value};
use std::{env, time::Duration};
use tokio::time::{sleep, timeout};
use url::{Host, Url};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Task {
    id: String,
    lease: String,
    platform: String,
    product: String,
    selling_points: String,
    audience: String,
    price_cents: i64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    task: Option<Task>,
}

#[derive(Deserialize)]
struct Ack {
    ok: bool,
}

struct Worker {
    client: Client,
    claim: Url,
    complete: Url,
    name: String,
}

impl Worker {
    fn new(server: &str, token: &str, name: &str) -> Result<Self> {
        ensure!(
            token.len() >= 32 && token.bytes().all(|c| c.is_ascii_graphic()),
            "QCO_WORKER_TOKEN 应为至少 32 位随机可见 ASCII 字符"
        );
        ensure!(
            (1..=48).contains(&name.chars().count())
                && name != "本机"
                && name
                    .chars()
                    .all(|c| c.is_alphanumeric() || "._-".contains(c))
                && !name.contains(token),
            "QCO_WORKER_NAME 限 1 至 48 字的字母、汉字、数字、点、横线和下划线，不可为本机"
        );
        let url = Url::parse(server).map_err(|_| anyhow!("QCO_SERVER 地址格式无效"))?;
        let local = match url.host() {
            Some(Host::Domain(name)) => name == "localhost",
            Some(Host::Ipv4(ip)) => ip.is_loopback(),
            Some(Host::Ipv6(ip)) => ip.is_loopback(),
            None => false,
        };
        ensure!(
            (url.scheme() == "https" || (local && url.scheme() == "http"))
                && url.has_host()
                && url.path() == "/"
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            "QCO_SERVER 应为 HTTPS 根地址，仅本机回环可用 HTTP"
        );
        let mut auth = HeaderValue::from_str(&format!("Bearer {token}"))
            .map_err(|_| anyhow!("工作者令牌格式错误"))?;
        auth.set_sensitive(true);
        let mut headers = HeaderMap::new();
        headers.insert(AUTHORIZATION, auth);
        let client = Client::builder()
            .default_headers(headers)
            .redirect(reqwest::redirect::Policy::none())
            .retry(reqwest::retry::never())
            .no_proxy()
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(10))
            .build()
            .map_err(|_| anyhow!("无法初始化工作者连接"))?;
        Ok(Self {
            client,
            claim: url.join("/api/worker/claim")?,
            complete: url.join("/api/worker/complete")?,
            name: name.to_owned(),
        })
    }

    // Reject redirects, oversized responses and malformed data without logging any body.
    async fn post<T: DeserializeOwned>(&self, url: &Url, data: Value) -> Result<T> {
        const LIMIT: usize = 64 * 1024;
        let mut response = self
            .client
            .post(url.clone())
            .json(&data)
            .send()
            .await
            .map_err(|_| anyhow!("工作台暂不可达"))?;
        ensure!(response.status() == StatusCode::OK, "工作台未接受请求");
        let mut buf = Vec::new();
        while let Some(chunk) = response
            .chunk()
            .await
            .map_err(|_| anyhow!("工作台响应中断"))?
        {
            ensure!(chunk.len() <= LIMIT - buf.len(), "工作台响应过大");
            buf.extend_from_slice(&chunk);
        }
        serde_json::from_slice(&buf).map_err(|_| anyhow!("工作台响应格式无效"))
    }

    async fn poll(&self) -> Result<()> {
        let claim: Claim = self.post(&self.claim, json!({"name": self.name})).await?;
        let Some(task) = claim.task else {
            return Ok(());
        };
        ensure!(
            !task.id.is_empty()
                && !task.lease.is_empty()
                && PLATFORMS.contains(&task.platform.as_str())
                && !task.product.trim().is_empty()
                && (1..=100_000_000).contains(&task.price_cents),
            "任务字段无效"
        );
        let draft = generate(
            &task.platform,
            &task.product,
            &task.selling_points,
            &task.audience,
            task.price_cents,
        );
        // Never resubmit after an ambiguous response. The server owns lease expiry.
        let reply: Ack = self
            .post(
                &self.complete,
                json!({
                    "name":self.name, "id":task.id, "lease":task.lease, "draft":draft
                }),
            )
            .await?;
        ensure!(reply.ok, "工作台未确认收稿");
        Ok(())
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    let get = |name| env::var(name).map_err(|_| anyhow!("请设置 {name}"));
    let worker = Worker::new(
        &get("QCO_SERVER")?,
        &get("QCO_WORKER_TOKEN")?,
        &get("QCO_WORKER_NAME")?,
    )?;
    eprintln!("文案工作者已启动。按 Ctrl+C 停止。");
    let mut interval = 2u64;
    loop {
        // Stay below the 30-second lease, including the initial claim round-trip.
        if matches!(
            timeout(Duration::from_secs(25), worker.poll()).await,
            Ok(Ok(()))
        ) {
            interval = 2;
        } else {
            interval = (interval * 2).min(30);
            eprintln!("本轮未完成，{interval} 秒后重新领取任务。");
        }
        sleep(Duration::from_secs(interval)).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::post, Json, Router};
    use tokio::{net::TcpListener, sync::mpsc};

    const KEY: &str = "only-a-fake-test-token-32-characters";
    const NAME: &str = "测试机-01";

    #[tokio::test]
    async fn enforces_transport_and_identity() {
        for url in [
            "https://example.invalid",
            "http://localhost:80",
            "http://[::1]",
        ] {
            assert!(Worker::new(url, KEY, NAME).is_ok());
        }
        for url in [
            "http://example.invalid",
            "http://localhost.example.org",
            "https://user@host",
            "https://host/p",
            "https://host/?q=test",
        ] {
            assert!(Worker::new(url, KEY, NAME).is_err());
        }
        assert!(Worker::new("http://localhost", "short", NAME).is_err());
        assert!(Worker::new("http://localhost", KEY, KEY).is_err());
        assert!(Worker::new("http://localhost", KEY, &"字".repeat(49)).is_err());
    }

    #[tokio::test]
    async fn claims_one_task_and_posts_only_a_draft_once_even_if_ack_fails() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let server = format!("http://{}", listener.local_addr().unwrap());
        let (send, mut received) = mpsc::unbounded_channel();
        let task = json!({"id":"sample-id","lease":"sample-lease","platform":"小红书",
            "product":"样品","selling_points":"磨砂","audience":"测试人员","price_cents":5000});
        let mut invalid = task.clone();
        invalid["command"] = json!("unexpected");
        let (claims, queue) = mpsc::unbounded_channel();
        let mut rejected = task.clone();
        rejected["id"] = json!("rejected");
        for item in [Value::Null, invalid, task, rejected] {
            claims.send(json!({"task":item})).unwrap();
        }
        let queue = std::sync::Arc::new(tokio::sync::Mutex::new(queue));
        let app = Router::new()
            .route(
                "/api/worker/claim",
                post(move |headers: HeaderMap, Json(data): Json<Value>| {
                    let queue = queue.clone();
                    async move {
                        assert_eq!(headers[AUTHORIZATION], format!("Bearer {KEY}"));
                        assert_eq!(data, json!({"name":NAME}));
                        Json(queue.lock().await.try_recv().unwrap())
                    }
                }),
            )
            .route(
                "/api/worker/complete",
                post(move |headers: HeaderMap, Json(data): Json<Value>| {
                    let send = send.clone();
                    async move {
                        assert_eq!(headers[AUTHORIZATION], format!("Bearer {KEY}"));
                        let ok = data["id"] == "sample-id";
                        send.send(data).unwrap();
                        Json(json!({"ok":ok}))
                    }
                }),
            );
        let handle = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let worker = Worker::new(&server, KEY, NAME).unwrap();
        worker.poll().await.unwrap();
        assert!(worker.poll().await.is_err());
        assert!(received.is_empty());
        worker.poll().await.unwrap();
        assert!(worker.poll().await.is_err());
        for id in ["sample-id", "rejected"] {
            assert_eq!(
                received.try_recv().unwrap(),
                json!({"name":NAME,"id":id,"lease":"sample-lease",
                "draft":generate("小红书","样品","磨砂","测试人员",5000)})
            );
        }
        assert!(received.is_empty());
        handle.abort();
    }
}
