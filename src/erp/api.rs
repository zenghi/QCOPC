use super::*;
use crate::engine::Engine;
use axum::{
    extract::{rejection::JsonRejection, Path, State},
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
    routing::post,
    Json, Router,
};

pub fn routes() -> Router<Engine> {
    Router::new()
        .route("/api/erp/items", post(item))
        .route("/api/erp/adjust", post(adjust))
        .route("/api/erp/orders", post(order))
        .route("/api/erp/orders/{id}/ship", post(ship))
        .route("/api/erp/orders/{id}/cancel", post(cancel))
        .route("/api/erp/purchases", post(purchase))
        .route("/api/erp/purchases/{id}/receive", post(receive))
        .route("/api/erp/purchases/{id}/cancel", post(cancel_purchase))
        .route("/api/erp/import", post(import))
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Request<T> {
    request_id: String,
    #[serde(flatten)]
    body: T,
}
type Input<T> = Result<Json<Request<T>>, JsonRejection>;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Open {
    sku: String,
    name: String,
    on_hand: i64,
    #[serde(default)]
    safety_stock: i64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Adjust {
    sku: String,
    delta: i64,
    note: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Sale {
    number: String,
    lines: Vec<Line>,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Buy {
    number: String,
    sku: String,
    qty: i64,
    #[serde(default)]
    supplier: String,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Receive {
    receipt: String,
    qty: i64,
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Empty {}

// Only the import route returns a minimal acknowledgement, never the owner
// snapshot. The import key cannot suppress a later owner action with the same ID.
fn mutate<T: Serialize>(
    engine: Engine,
    uri: Uri,
    input: Input<T>,
    change: impl FnOnce(&mut Erp, T) -> Validation<Option<String>>,
) -> Response {
    let is_import = uri.path() == "/api/erp/import";
    let result=engine.store.change(|ledger|{
        let Json(req)=input.map_err(|_|"请检查字段、数量和 JSON 格式")?;
        ensure(!req.request_id.is_empty() && req.request_id.len()<=128 &&
            req.request_id.chars().all(|c| c.is_ascii_alphanumeric() || "-._:/".contains(c)),
            "请提供有效的请求标识")?;
        let request=json!({"path":uri.path(),"data":req.body});
        ensure(!engine.bridges.sensitive(&request) && !engine.bridges.sensitive(&json!(req.request_id)),
               "资料含访问凭证，请移除后重试")?;
        let key=format!("{}:{}",if is_import {"import"} else {"owner"},req.request_id);
        if let Some(old)=ledger.erp.requests.get(&key) {
            ensure(old==&request,"同一请求标识不能用于不同业务")?;
        } else {
            if let Some(note)=change(&mut ledger.erp,req.body)? {
                ledger.log("",note,"ok");
            }
            ledger.erp.requests.insert(key,request.clone());
        }
        if is_import {
            let number=request["data"]["number"].as_str().ok_or("缺少订单号")?;
            let order=ledger.erp.orders.iter().find(|o| o.source=="import"&&o.number==number)
                .ok_or("未找到对应的导入记录")?;
            Ok(Some(json!({"accepted":true,"order_id":order.id,"number":order.number,"status":order.status})))
        } else {
            Ok(None)
        }
    });
    match result {
        Err(error) => (StatusCode::BAD_REQUEST, Json(json!({"error":error}))).into_response(),
        Ok(ack) => Json(ack.unwrap_or_else(|| engine.snapshot())).into_response(),
    }
}

async fn item(State(e): State<Engine>, uri: Uri, input: Input<Open>) -> Response {
    mutate(e, uri, input, |erp, b| {
        let note = format!("物料 {} 已建账", b.sku);
        erp.open_item(b.sku, b.name, b.on_hand, b.safety_stock)?;
        Ok(Some(note))
    })
}

async fn adjust(State(e): State<Engine>, uri: Uri, input: Input<Adjust>) -> Response {
    mutate(e, uri, input, |erp, b| {
        erp.adjust(&b.sku, b.delta, &b.note)?;
        Ok(Some(format!("物料 {} · 盘点调整 {:+}", b.sku, b.delta)))
    })
}

async fn order(State(e): State<Engine>, uri: Uri, input: Input<Sale>) -> Response {
    mutate(e, uri, input, |erp, b| {
        erp.order(b.number, b.lines, "owner")
    })
}

async fn import(State(e): State<Engine>, uri: Uri, input: Input<Sale>) -> Response {
    mutate(e, uri, input, |erp, b| {
        erp.order(b.number, b.lines, "import")
    })
}

async fn ship(
    State(e): State<Engine>,
    Path(id): Path<String>,
    uri: Uri,
    input: Input<Empty>,
) -> Response {
    mutate(e, uri, input, |erp, _| {
        erp.close_order(&id, true)?;
        Ok(Some("已登记发货并扣减库存".into()))
    })
}

async fn cancel(
    State(e): State<Engine>,
    Path(id): Path<String>,
    uri: Uri,
    input: Input<Empty>,
) -> Response {
    mutate(e, uri, input, |erp, _| {
        erp.close_order(&id, false)?;
        Ok(Some("销售单已取消，已重新分配库存".into()))
    })
}

async fn purchase(State(e): State<Engine>, uri: Uri, input: Input<Buy>) -> Response {
    mutate(e, uri, input, |erp, b| {
        let note = format!("采购单 {} · {} 共 {} 件", b.number, b.sku, b.qty);
        erp.purchase(b.number, b.sku, b.supplier, b.qty)?;
        Ok(Some(note))
    })
}

async fn receive(
    State(e): State<Engine>,
    Path(id): Path<String>,
    uri: Uri,
    input: Input<Receive>,
) -> Response {
    mutate(e, uri, input, |erp, b| {
        let note = format!("到货凭单 {} · 已入库 {} 件", b.receipt, b.qty);
        Ok(erp.receive(&id, b.receipt, b.qty)?.then_some(note))
    })
}

async fn cancel_purchase(
    State(e): State<Engine>,
    Path(id): Path<String>,
    uri: Uri,
    input: Input<Empty>,
) -> Response {
    mutate(e, uri, input, |erp, _| {
        erp.cancel_purchase(&id)?;
        Ok(Some("采购单未到部分已取消".into()))
    })
}
