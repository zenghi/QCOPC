//! Same-origin UI and owner API. Worker routes have separate credentials and
//! expose only the public fields of their current leased task.
use crate::{
    content::Draft,
    domain::*,
    engine::{Completion, Engine},
};
use axum::{
    extract::{rejection::JsonRejection, DefaultBodyLimit, Path, Request, State},
    http::{header, HeaderMap, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::Deserialize;
use serde_json::{json, Value};
use subtle::ConstantTimeEq;

#[derive(Clone)]
pub struct Tokens {
    pub owner: Option<String>,
    pub worker: Option<String>,
    pub erp: Option<String>,
    pub vendor_demo: Option<String>,
}

fn matches_token(headers: &HeaderMap, expected: &str) -> bool {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .is_some_and(|t| bool::from(t.as_bytes().ct_eq(expected.as_bytes())))
}
fn error(status: StatusCode, msg: &str) -> Response {
    (status, Json(json!({"error":msg}))).into_response()
}

async fn protect(
    State((tokens, engine)): State<(Tokens, Engine)>,
    mut request: Request,
    next: Next,
) -> Response {
    let headers = request.headers();
    let host = headers
        .get(header::HOST)
        .and_then(|h| h.to_str().ok())
        .unwrap_or("");
    if tokens.owner.is_none() {
        let addr = host.parse::<axum::http::uri::Authority>();
        if !addr.is_ok_and(|v| matches!(v.host(), "localhost" | "127.0.0.1" | "[::1]")) {
            return error(
                StatusCode::FORBIDDEN,
                "本机模式只允许使用 localhost 或回环地址",
            );
        }
    }
    if let Some(origin) = headers.get(header::ORIGIN) {
        if !origin
            .to_str()
            .is_ok_and(|v| v == format!("https://{host}") || v == format!("http://{host}"))
        {
            return error(StatusCode::FORBIDDEN, "禁止跨站请求");
        }
    }
    let path = request.uri().path();
    if path == "/api/node/join" {
        // A one-use bearer invitation is validated by the join handler itself.
        if tokens.owner.is_none() {
            return error(StatusCode::UNAUTHORIZED, "请先配置负责人令牌");
        }
    } else if path.starts_with("/api/node/") {
        let Some(name) = engine.node_identity(headers) else {
            return error(StatusCode::UNAUTHORIZED, "节点身份验证失败");
        };
        request.extensions_mut().insert(name);
    } else if path.starts_with("/api/") {
        let ok = if path == "/api/referrals/events" {
            tokens
                .vendor_demo
                .as_ref()
                .is_some_and(|t| matches_token(headers, t))
        } else if path == "/api/inbox/permit" {
            crate::inbox::enabled()
                && std::env::var("QCO_SOCIAL_INBOX_TOKEN").is_ok_and(|t| matches_token(headers, &t))
        } else if path == "/api/erp/import" {
            tokens
                .erp
                .as_ref()
                .is_some_and(|t| matches_token(headers, t))
        } else if path.starts_with("/api/worker/") {
            tokens
                .worker
                .as_ref()
                .is_some_and(|t| matches_token(headers, t))
        } else {
            tokens
                .owner
                .as_ref()
                .is_none_or(|t| matches_token(headers, t))
        };
        if !ok {
            return error(StatusCode::UNAUTHORIZED, "请输入有效访问令牌");
        }
    }
    let mut response = next.run(request).await;
    let h = response.headers_mut();
    h.insert(header::CACHE_CONTROL, "no-store".parse().unwrap());
    h.insert(header::X_CONTENT_TYPE_OPTIONS, "nosniff".parse().unwrap());
    h.insert(header::CONTENT_SECURITY_POLICY,"default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data: blob:; media-src 'self' blob:; frame-ancestors 'none'; object-src 'none'; base-uri 'none'; form-action 'self'".parse().unwrap());
    h.insert(header::REFERRER_POLICY, "no-referrer".parse().unwrap());
    response
}
pub fn routes(state: Engine, tokens: Tokens) -> Router {
    Router::new()
        .merge(crate::erp::routes())
        .merge(crate::inbox::routes())
        .merge(crate::referrals::routes(state.referral_simulation))
        .route(
            "/inbox.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/inbox.js"),
                )
            }),
        )
        .route(
            "/erp.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/erp.js"),
                )
            }),
        )
        .route(
            "/erp.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/erp.css"),
                )
            }),
        )
        .route(
            "/",
            get(async || axum::response::Html(include_str!("../web/index.html"))),
        )
        .route(
            "/app.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/app.js"),
                )
            }),
        )
        .route(
            "/style.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/style.css"),
                )
            }),
        )
        .route(
            "/orbit.svg",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "image/svg+xml")],
                    include_str!("../web/orbit.svg"),
                )
            }),
        )
        .route(
            "/api/state",
            get(async |State(e): State<Engine>| Json(e.snapshot())),
        )
        .route("/api/assignments", post(assign))
        .route("/api/assignments/{id}/pause", post(pause_assignment))
        .route("/api/assignments/{id}/retry", post(retry_assignment))
        .route("/api/goals", post(create))
        .route("/api/pause", post(pause))
        .route("/api/emergency-pause", post(emergency_pause))
        .route(
            "/api/inbox/permit",
            get(async |State(e): State<Engine>| {
                Json(json!({"enabled":e.store.read(|l|!l.paused)}))
            }),
        )
        .route("/api/goals/{id}/pause", post(pause_goal))
        .route("/api/goals/{id}/order", post(order))
        .route("/api/goals/{id}/stock", post(stock))
        .route("/api/jobs/{id}/draft", post(draft))
        .route("/api/jobs/{id}/resolve", post(resolve))
        .route("/api/worker/claim", post(claim))
        .route("/api/worker/complete", post(complete))
        .layer(DefaultBodyLimit::max(64 * 1024))
        .merge(crate::fleet::routes())
        .layer(middleware::from_fn_with_state(
            (tokens, state.clone()),
            protect,
        ))
        .with_state(state)
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Toggle {
    paused: bool,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    receipt: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Name {
    name: String,
}
type Input<T> = Result<Json<T>, JsonRejection>;
fn body<T>(input: Input<T>) -> Validation<T> {
    input
        .map(|Json(v)| v)
        .map_err(|_| "请检查 JSON 格式、字段类型和请求大小".into())
}
fn reply(res: Validation<Value>) -> Response {
    match res {
        Ok(v) => Json(v).into_response(),
        Err(msg) => error(StatusCode::BAD_REQUEST, &msg),
    }
}
fn after(e: &Engine, status: Validation<()>) -> Response {
    reply(status.map(|_| e.snapshot()))
}
async fn create(State(e): State<Engine>, p: Input<Plan>) -> Response {
    after(
        &e,
        e.store.change(|l| {
            let plan = body(p)?;
            if e.bridges.sensitive(&json!(plan)) {
                return Err("请先移除资料中的访问凭证".into());
            }
            e.fleet.validate(&l.fleet, &plan)?;
            l.create(plan, &e.model_profile, &e.allowed, &e.target)
        }),
    )
}
// Keep this route independent of snapshot size and subscription status.
async fn emergency_pause(State(e): State<Engine>, p: Input<Retry>) -> Response {
    reply(body(p).and_then(|_| {
        if !e.store.read(|l| l.paused) {
            e.store.change(|l| {
                l.paused = true;
                l.log(
                    "",
                    "已紧急暂停主机新派工，请核实在途操作与独立渠道服务",
                    "warn",
                );
                Ok(())
            })?;
        }
        Ok(json!({"paused":true}))
    }))
}
async fn pause(State(e): State<Engine>, p: Input<Toggle>) -> Response {
    after(
        &e,
        e.store.change(|l| {
            l.paused = body(p)?.paused;
            l.log(
                "",
                if l.paused {
                    "已暂停新派工，执行中的外部操作仍可能完成"
                } else {
                    "自动调度已恢复"
                },
                "info",
            );
            Ok(())
        }),
    )
}
async fn pause_goal(State(e): State<Engine>, Path(id): Path<String>, p: Input<Toggle>) -> Response {
    after(
        &e,
        e.store.change(|l| {
            let goal = l
                .goals
                .iter_mut()
                .find(|g| g.id == id)
                .ok_or("目标不存在")?;
            let paused = body(p)?.paused;
            goal.paused = paused;
            l.log(
                &id,
                if paused {
                    "目标暂停派工"
                } else {
                    "目标恢复调度"
                },
                "info",
            );
            Ok(())
        }),
    )
}
async fn order(State(e): State<Engine>, Path(id): Path<String>, p: Input<OrderAction>) -> Response {
    after(&e, e.store.change(|l| l.order(&id, body(p)?)))
}
async fn draft(State(e): State<Engine>, Path(id): Path<String>, p: Input<Draft>) -> Response {
    after(&e, body(p).and_then(|d| e.edit(&id, d)))
}
async fn resolve(State(e): State<Engine>, Path(id): Path<String>, p: Input<Receipt>) -> Response {
    after(&e, body(p).and_then(|r| e.resolve(&id, &r.receipt)))
}
async fn claim(State(e): State<Engine>, p: Input<Name>) -> Response {
    reply(body(p).and_then(|n| e.claim(&n.name)))
}
async fn complete(State(e): State<Engine>, p: Input<Completion>) -> Response {
    reply(
        body(p)
            .and_then(|d| e.complete(d))
            .map(|_| json!({"ok":true})),
    )
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Stock {
    stock: i64,
    reserved: i64,
}
async fn stock(State(e): State<Engine>, Path(id): Path<String>, p: Input<Stock>) -> Response {
    after(
        &e,
        e.store.change(|l| {
            let s = body(p)?;
            l.stock(&id, s.stock, s.reserved)
        }),
    )
}
async fn assign(State(e): State<Engine>, p: Input<crate::assignments::Brief>) -> Response {
    after(
        &e,
        e.store.change(|l| {
            let brief = body(p)?;
            if e.bridges.sensitive(&json!(brief)) {
                return Err("请先移除委派中的访问凭证".into());
            }
            l.assign(brief, &e.model_profile)
        }),
    )
}
async fn pause_assignment(
    State(e): State<Engine>,
    Path(id): Path<String>,
    p: Input<Toggle>,
) -> Response {
    after(
        &e,
        e.store.change(|l| {
            let item = l.assignment(&id)?;
            item.paused = body(p)?.paused;
            Ok(())
        }),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Retry {}
async fn retry_assignment(
    State(e): State<Engine>,
    Path(id): Path<String>,
    p: Input<Retry>,
) -> Response {
    after(
        &e,
        e.store.change(|l| {
            body(p)?;
            l.retry_assignment(&id, &e.model_profile)
        }),
    )
}
