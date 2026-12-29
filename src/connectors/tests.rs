// Every HTTP test binds only an ephemeral loopback port. No real keys or posts.
use super::*;
use axum::{
    http::{HeaderMap, Method, Uri},
    response::{IntoResponse, Redirect, Response as MockResponse},
    Json, Router,
};
use tokio::{net::TcpListener, sync::mpsc, task::JoinHandle};

const MODEL_KEY: &str = "mock-model-key";
const PUBLISH_KEY: &str = "mock-publish-key";

fn config(models: Option<&str>, publisher: Option<&str>) -> Result<Connectors> {
    Connectors::configure(|name| {
        Ok(match name {
            "QCO_MODELS" => models,
            "QCO_PUBLISH_URL" => publisher,
            "QCO_PUBLISH_TOKEN" => publisher.map(|_| PUBLISH_KEY),
            "DEMO_KEY" => Some(MODEL_KEY),
            _ => None,
        }
        .map(str::to_owned))
    })
}

fn model(label: &str, url: &str) -> Value {
    json!({"label": label, "base_url":url, "model":"demo-model","key_env":"DEMO_KEY"})
}

fn draft() -> Value {
    json!({"title":"示例标题","kind":"图文","body":"测试文案","asset":"产品近照"})
}

fn input() -> Value {
    json!({"platform":"小红书","product":"样品","selling_points":"演示",
        "audience":"测试人员","price_cents":1200,"draft":draft()})
}

struct Call {
    path: String,
    headers: HeaderMap,
    body: Value,
}

struct Mock {
    url: String,
    calls: mpsc::UnboundedReceiver<Call>,
    server: JoinHandle<()>,
}

impl Drop for Mock {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Mock {
    async fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (send, calls) = mpsc::unbounded_channel();
        let app = Router::new().fallback(
            move |method: Method, uri: Uri, headers: HeaderMap, Json(body): Json<Value>| {
                let send = send.clone();
                async move {
                    assert_eq!(method, Method::POST);
                    let path = uri.path().to_owned();
                    let _ = send.send(Call {
                        path: path.clone(),
                        headers,
                        body,
                    });
                    respond(&path).await
                }
            },
        );
        let server = tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        Self { url, calls, server }
    }
    fn at(&self, suffix: &str) -> String {
        format!("{}/{}", self.url, suffix)
    }
    fn next(&mut self) -> Call {
        self.calls.try_recv().expect("expected one POST")
    }
}

async fn respond(path: &str) -> MockResponse {
    let accepted = json!({"published":true,"receipt_id":"post-001"});
    match path {
        path if path.starts_with("/text-") => {
            let content = match path.split('/').nth(1).unwrap() {
                "text-pass" => "通过，内容完整。".into(),
                "text-fix" => "返工，请补充验收标准。".into(),
                "text-secret" => "mock-owner-secret".into(),
                "text-private" => "请联系 sample@example.invalid".into(),
                "text-plan" => "案".repeat(2500),
                "text-body" => "稿".repeat(12000),
                "text-over" => "超".repeat(12001),
                "text-long-review" => "通过".to_owned() + &"评".repeat(1999),
                _ => "普通撰写结果".into(),
            };
            Json(json!({"choices":[{"message":{"content":content},"finish_reason":"stop"}]}))
                .into_response()
        }
        "/valid/chat/completions" | "/reflect/chat/completions" | "/malformed/chat/completions" => {
            let mut data = draft();
            if path.starts_with("/reflect/") {
                data["body"] = json!(MODEL_KEY);
            }
            if path.starts_with("/malformed/") {
                data["title"] = json!(" ");
            }
            Json(json!({"choices":[{"message":{"content":data.to_string()},"finish_reason":"stop"}]})).into_response()
        }
        "/slow/chat/completions" => {
            tokio::time::sleep(Duration::from_secs(5)).await;
            StatusCode::NO_CONTENT.into_response()
        }
        "/ack" => (StatusCode::CREATED, Json(accepted)).into_response(),
        "/pending" => (StatusCode::ACCEPTED, Json(accepted)).into_response(),
        "/partial" => Json(json!({"published":true})).into_response(),
        "/rejected" => Json(json!({"published":false})).into_response(),
        "/conflicting" => Json(json!({"published":false, "receipt_id":"maybe"})).into_response(),
        "/wrong-type" => Json(json!({"published":"true","receipt_id":"post-002"})).into_response(),
        "/echo" => Json(json!({"published":true,"receipt_id":PUBLISH_KEY})).into_response(),
        "/huge" => {
            Json(json!({"published":true,"receipt_id":"post-002","data":"X".repeat(140000)}))
                .into_response()
        }
        "/duplicate" => {
            r#"{"published":false,"published":true,"receipt_id":"post-003"}"#.into_response()
        }
        "/redirect" => Redirect::temporary("/ack").into_response(),
        _ => (
            StatusCode::SERVICE_UNAVAILABLE,
            format!("{PUBLISH_KEY}:{MODEL_KEY}"),
        )
            .into_response(),
    }
}

#[tokio::test]
async fn offline_by_default() {
    let c = config(None, None).unwrap();
    assert!(c.labels().is_empty());
    assert!(!c.can_publish());
    assert_eq!(c.compose(input()).await.unwrap_err(), NO_MODEL);
    assert!(c.publish("ID", input()).await.is_err());
}

#[tokio::test]
async fn validates_endpoints_and_credentials_without_disclosing_secrets() {
    for url in [
        "http://example.com/v1",
        "http://localhost.example.invalid",
        "file:///foo",
        "https://test:password@example.com",
        "https://example.com?token=hidden",
        "https://example.com/#secret",
    ] {
        assert!(config(None, Some(url)).is_err());
        assert!(config(Some(&json!([model("demo", url)]).to_string()), None).is_err());
    }
    for url in [
        "https://example.invalid/v1",
        "http://localhost:4040",
        "http://127.0.0.1:8000",
        "http://[::1]",
    ] {
        assert!(config(None, Some(url)).unwrap().can_publish());
    }
    assert!(Connectors::configure(|k| Ok(
        (k == "QCO_PUBLISH_TOKEN").then(|| PUBLISH_KEY.to_owned())
    ))
    .is_err());
    let mut m = model("demo", "https://example.invalid");
    assert!(config(Some(&json!([m, m]).to_string()), None).is_err());
    m["key_env"] = json!("UNSET_KEY");
    assert!(config(Some(&json!([m]).to_string()), None).is_err());
    m["secret"] = json!(MODEL_KEY);
    let err = config(Some(&json!([m]).to_string()), None).err().unwrap();
    assert!(!format!("{err:?}").contains(MODEL_KEY));
}

#[tokio::test]
async fn sequential_failover_on_timeout_error_bad_output_or_echo() {
    let mut mock = Mock::start().await;
    let models = json!([
        model("超时", &mock.at("slow")),
        model("故障", &mock.at("down/")),
        model("空字段", &mock.at("malformed")),
        model("泄露", &mock.at("reflect")),
        model("正常", &mock.at("valid/chat/completions/")),
    ]);
    let mut c = config(Some(&models.to_string()), None).unwrap();
    c.model_timeout = Duration::from_millis(300);
    assert_eq!(c.labels(), ["超时", "故障", "空字段", "泄露", "正常"]);
    let mut data = input();
    data["cost_cents"] = json!(345);
    data["draft"]["private"] = json!("private note");
    let (actual, label) = c.compose(data).await.unwrap();
    assert_eq!(label, "正常");
    assert_eq!(serde_json::to_value(actual).unwrap(), draft());
    for suffix in ["slow", "down", "malformed", "reflect", "valid"] {
        let call = mock.next();
        assert_eq!(call.path, format!("/{suffix}/chat/completions"));
        assert_eq!(call.headers[AUTHORIZATION], format!("Bearer {MODEL_KEY}"));
        assert_eq!(call.body["model"], "demo-model");
        let message = call.body["messages"][1]["content"].as_str().unwrap();
        assert_eq!(serde_json::from_str::<Value>(message).unwrap(), input());
    }
    assert!(mock.calls.is_empty());
}

#[tokio::test]
async fn sends_job_once_and_requires_explicit_receipt() {
    let mut mock = Mock::start().await;
    let c = config(None, Some(&mock.at("ack"))).unwrap();
    let data = json!({"job_id":"job-17","platform":"小红书","product":"样品","draft":draft()});
    // The host may withdraw permission after serialization, before send.
    drop(c.prepare_publish("job-17", data.clone()).unwrap());
    assert!(c
        .prepare_publish("job-17", data.clone())
        .unwrap()
        .send_simulation(|| true)
        .await
        .is_err());
    assert!(mock.calls.is_empty());
    assert_eq!(c.publish("job-17", data.clone()).await.unwrap(), "post-001");
    let call = mock.next();
    assert_eq!(call.path, "/ack");
    assert_eq!(call.headers[AUTHORIZATION], format!("Bearer {PUBLISH_KEY}"));
    assert_eq!(call.headers["Idempotency-Key"], "job-17");
    assert_eq!(call.body, data);
    for path in [
        "down",
        "redirect",
        "pending",
        "partial",
        "wrong-type",
        "conflicting",
        "duplicate",
        "echo",
        "huge",
        "rejected",
    ] {
        let c = config(None, Some(&mock.at(path))).unwrap();
        let err = c
            .publish(&format!("job-{path}"), input())
            .await
            .unwrap_err();
        assert_eq!(
            err,
            if path == "rejected" {
                DECLINED
            } else {
                UNKNOWN
            }
        );
        assert_eq!(mock.next().path, format!("/{path}"));
        assert!(mock.calls.is_empty());
    }
    for invalid in ["", "bad\nkey", PUBLISH_KEY] {
        assert!(c.publish(invalid, input()).await.is_err());
    }
    assert!(mock.calls.is_empty());
}

#[test]
fn separate_inbound_bridge_x_and_model_credentials() {
    let reserved = [
        "QCO_TOKEN",
        "QCO_WORKER_TOKEN",
        "QCO_PUBLISH_TOKEN",
        "QCO_X_USER_TOKEN",
    ];
    for (i, &name) in reserved.iter().enumerate() {
        // A second name for the same secret must not bypass the reserved-name check.
        for alias in [name, "DEMO_KEY"] {
            let mut config = model("模型", "https://example.invalid/v1");
            config["key_env"] = json!(alias);
            let err = Connectors::configure(|k| {
                Ok(match k {
                    "QCO_MODELS" => Some(json!([config]).to_string()),
                    "QCO_PUBLISH_URL" if name == "QCO_PUBLISH_TOKEN" => {
                        Some("https://bridge.invalid".into())
                    }
                    _ if k == name || k == alias => Some(MODEL_KEY.to_owned()),
                    _ => None,
                })
            })
            .err()
            .expect("reserved token should not be sent to a model");
            assert!(!format!("{err:?}").contains(MODEL_KEY));
        }
        for &other in &reserved[..i] {
            let err = Connectors::configure(|k| {
                Ok(match k {
                    "QCO_PUBLISH_URL" if [name, other].contains(&"QCO_PUBLISH_TOKEN") => {
                        Some("https://bridge.invalid".into())
                    }
                    _ if k == name || k == other => Some(PUBLISH_KEY.to_owned()),
                    _ => None,
                })
            })
            .err()
            .expect("different roles must not share a credential");
            assert!(!format!("{err:?}").contains(PUBLISH_KEY));
        }
    }
}

#[tokio::test]
async fn model_keys_are_scoped_to_one_origin() {
    let primary = model("主笔", "https://a.example.invalid/v1");
    let same = model("备用", "https://a.example.invalid:443/other");
    assert!(config(Some(&json!([primary, same]).to_string()), None).is_ok());
    for url in [
        "https://a.example.invalid:8443",
        "https://b.example.invalid",
    ] {
        let other = model("备用", url);
        assert!(config(Some(&json!([primary, other]).to_string()), None).is_err());
    }
}

fn brief() -> Value {
    json!({"kind":"说明","title":"编写提纲","brief":"面向新同事","plan":"","result":"","feedback":""})
}

fn delegation_config(mock: &Mock, routes: &[&str]) -> Connectors {
    let list: Vec<_> = routes
        .iter()
        .map(|name| model(name, &mock.at(name)))
        .collect();
    Connectors::configure(|k| {
        Ok(match k {
            "QCO_TOKEN" => Some("mock-owner-secret".into()),
            "QCO_WORKER_TOKEN" => Some("mock-worker-secret".into()),
            "QCO_X_USER_TOKEN" => Some("mock-X-secret".into()),
            "QCO_PUBLISH_TOKEN" => Some(PUBLISH_KEY.into()),
            "QCO_PUBLISH_URL" => Some(mock.at("ack")),
            "QCO_MODELS" => Some(json!(list).to_string()),
            "DEMO_KEY" => Some(MODEL_KEY.into()),
            _ => None,
        })
    })
    .unwrap()
}

#[tokio::test]
async fn delegates_only_text_fields_and_scopes_credentials() {
    let mut mock = Mock::start().await;
    let c = delegation_config(&mock, &["text-secret", "text-private", "text-ok"]);
    assert!(c.delegate("publish", brief()).await.is_err());
    assert!(c.delegate("planning", json!({})).await.is_err());
    for field in ["kind", "title", "brief", "plan", "result", "feedback"] {
        for secret in [
            "mock-owner-secret",
            "mock-worker-secret",
            "mock-X-secret",
            MODEL_KEY,
            PUBLISH_KEY,
            "sample@example.invalid",
        ] {
            let mut data = brief();
            data[field] = json!(secret);
            let error = c.delegate("writing", data).await.unwrap_err();
            assert!(!error.contains(secret));
        }
    }
    assert!(mock.calls.is_empty());
    let mut data = brief();
    data["owner"] = json!("must not be forwarded");
    let (result, label) = c.delegate("writing", data).await.unwrap();
    assert_eq!(result, "普通撰写结果");
    assert_eq!(label, "text-ok");
    for name in ["text-secret", "text-private", "text-ok"] {
        let call = mock.next();
        assert_eq!(call.path, format!("/{name}/chat/completions"));
        assert!(call.body["tools"].is_null());
        let messages = &call.body["messages"];
        assert_eq!(messages[0]["role"], "system");
        assert!(messages[0]["content"]
            .as_str()
            .unwrap()
            .contains("不执行代码"));
        assert_eq!(
            serde_json::from_str::<Value>(messages[1]["content"].as_str().unwrap()).unwrap(),
            brief()
        );
    }
    assert!(mock.calls.is_empty());
}

#[tokio::test]
async fn reviewing_prefers_second_rejects_bad_verdict_and_wraps() {
    let mut mock = Mock::start().await;
    let c = delegation_config(&mock, &["text-pass", "text-ok", "text-long-review"]);
    let (text, label) = c.delegate("reviewing", brief()).await.unwrap();
    assert!(text.starts_with("通过"));
    assert_eq!(label, "text-pass");
    for name in ["text-ok", "text-long-review", "text-pass"] {
        assert_eq!(mock.next().path, format!("/{name}/chat/completions"));
    }
    let c = delegation_config(&mock, &["text-pass", "text-fix"]);
    assert!(c
        .delegate("reviewing", brief())
        .await
        .unwrap()
        .0
        .starts_with("返工"));
    assert_eq!(mock.next().path, "/text-fix/chat/completions");
    assert!(mock.calls.is_empty());
}

#[tokio::test]
async fn delegate_validates_character_limits_without_truncation() {
    let mock = Mock::start().await;
    let c = delegation_config(&mock, &["text-over", "text-body", "text-plan"]);
    for (stage, limit) in [("planning", 2500), ("writing", 12000), ("revising", 12000)] {
        let (result, label) = c.delegate(stage, brief()).await.unwrap();
        assert_eq!(result.chars().count(), limit);
        assert_eq!(
            label,
            if stage == "planning" {
                "text-plan"
            } else {
                "text-body"
            }
        );
    }
}

#[test]
fn receipt_lookup_stays_on_the_simulator_and_omits_publish_credentials() {
    let key = crate::domain::id();
    let ordinary = config(None, Some("http://127.0.0.1:8080/publish")).unwrap();
    assert!(ordinary.simulation_receipt(&key).is_none());
    let local = config(None, Some("http://127.0.0.1:8081/sim/publish")).unwrap();
    for invalid in ["", "sim-other", "../publish", "x?other"] {
        assert!(local.simulation_receipt(invalid).is_none());
    }
    let request = local.simulation_receipt(&key).unwrap().build().unwrap();
    assert_eq!(request.method(), Method::GET);
    assert_eq!(
        request.url().as_str(),
        format!("http://127.0.0.1:8081/sim/receipts/{key}")
    );
    assert!(request.body().is_none());
    assert!(!request.headers().contains_key(AUTHORIZATION));
    assert!(!request.headers().contains_key("cookie"));
}

#[test]
fn retry_after_waits_from_receipt_and_never_wraps_or_shortens() {
    let mut headers = HeaderMap::new();
    let now = 784111757; // Sun, 06 Nov 1994 08:49:17 GMT
    assert_eq!(retry_after(&headers, now), None);
    for value in ["", "-1", "20.5", "tomorrow"] {
        headers.append("retry-after", HeaderValue::from_static(value));
    }
    assert_eq!(retry_after(&headers, now), None);
    headers.append("retry-after", HeaderValue::from_static("20"));
    assert_eq!(retry_after(&headers, now), Some(21));
    headers.append(
        "retry-after",
        HeaderValue::from_static("Sun, 06 Nov 1994 08:49:47 GMT"),
    );
    assert_eq!(retry_after(&headers, now), Some(31));
    headers.append("retry-after", HeaderValue::from_static("1"));
    assert_eq!(retry_after(&headers, now), Some(31));
    headers.append(
        "retry-after",
        HeaderValue::from_static("99999999999999999999"),
    );
    assert_eq!(retry_after(&headers, now), Some(i64::MAX));
}
