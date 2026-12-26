//! Shared, single-warehouse inventory. Store::change commits the stock position,
//! order state, movement journal and idempotency record as one transaction.
use crate::domain::{id, now, Ledger, Validation};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

mod api;
pub use api::routes;

const MAX_QTY: i64 = 1_000_000;
const MAX_STOCK: i64 = 1_000_000_000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct Erp {
    items: BTreeMap<String, Item>,
    orders: Vec<Order>,
    purchases: Vec<Purchase>,
    movements: Vec<Movement>,
    requests: BTreeMap<String, Value>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Item {
    sku: String,
    name: String,
    on_hand: i64,
    reserved: i64,
    safety_stock: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Line {
    sku: String,
    qty: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum Status {
    Waiting,
    Reserved,
    Shipped,
    Cancelled,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Order {
    id: String,
    number: String,
    source: String,
    lines: Vec<Line>,
    status: Status,
    created_at: i64,
    updated_at: i64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Purchase {
    id: String,
    number: String,
    sku: String,
    supplier: String,
    qty: i64,
    received: i64,
    cancelled: bool,
    created_at: i64,
    receipts: BTreeMap<String, i64>,
}

impl Purchase {
    fn remaining(&self) -> i64 {
        if self.cancelled {
            0
        } else {
            self.qty - self.received
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Movement {
    at: i64,
    sku: String,
    reason: String,
    reference: String,
    delta: i64,
    reserved_delta: i64,
    on_hand: i64,
    reserved: i64,
}

fn ensure(ok: bool, msg: &str) -> Validation<()> {
    ok.then_some(()).ok_or_else(|| msg.to_owned())
}

fn number_ok(number: &str) -> bool {
    !number.is_empty()
        && number.chars().count() <= 64
        && number
            .chars()
            .all(|ch| ch.is_alphanumeric() || "-._/".contains(ch))
}

fn description_ok(text: &str) -> bool {
    !text.trim().is_empty()
        && text.chars().count() <= 80
        && !text.chars().any(char::is_control)
        && !crate::content::contains_private(text)
}

fn check_qty(qty: i64) -> Validation<()> {
    ensure((1..=MAX_QTY).contains(&qty), "数量必须在 1 至 100 万之间")
}

impl Erp {
    /// At capacity, continue replenishing SKUs needed for existing sales.
    /// Receipts, shipping, cancellations and idempotency entries must still fit.
    pub(crate) fn starts_new_business(&self, previous: &Self) -> bool {
        if self.items.len() > previous.items.len() || self.orders.len() > previous.orders.len() {
            return true;
        }
        self.purchases
            .iter()
            .skip(previous.purchases.len())
            .any(|purchase| {
                let sku = &purchase.sku;
                let Some(item) = previous.items.get(sku) else {
                    return true;
                };
                let waiting: i64 = previous
                    .orders
                    .iter()
                    .filter(|order| order.status == Status::Waiting)
                    .flat_map(|order| &order.lines)
                    .filter(|line| line.sku == *sku)
                    .map(|line| line.qty)
                    .sum();
                waiting <= item.on_hand - item.reserved + previous.incoming(sku)
            })
    }

    fn item(&self, sku: &str) -> Validation<&Item> {
        self.items
            .get(sku)
            .ok_or_else(|| "物料编码未登记，请先建档".into())
    }

    fn incoming(&self, sku: &str) -> i64 {
        self.purchases
            .iter()
            .filter(|p| p.sku == sku)
            .map(Purchase::remaining)
            .sum()
    }

    fn record(
        &mut self,
        sku: &str,
        delta: i64,
        reserve: i64,
        reason: &str,
        reference: &str,
    ) -> Validation<()> {
        let item = self.items.get_mut(sku).ok_or("物料编码未登记")?;
        let on_hand = item.on_hand + delta;
        let reserved = item.reserved + reserve;
        ensure(
            (0..=MAX_STOCK).contains(&on_hand) && (0..=on_hand).contains(&reserved),
            "库存不足或调整会挤占已预留数量",
        )?;
        item.on_hand = on_hand;
        item.reserved = reserved;
        self.movements.push(Movement {
            at: now(),
            sku: sku.into(),
            reason: reason.into(),
            reference: reference.into(),
            delta,
            reserved_delta: reserve,
            on_hand,
            reserved,
        });
        Ok(())
    }

    fn open_item(
        &mut self,
        sku: String,
        name: String,
        on_hand: i64,
        safety_stock: i64,
    ) -> Validation<()> {
        ensure(
            number_ok(&sku) && description_ok(&name),
            "请检查物料编码和名称",
        )?;
        ensure(!self.items.contains_key(&sku), "物料编码已存在")?;
        ensure(
            (0..=MAX_STOCK).contains(&on_hand) && (0..=MAX_QTY).contains(&safety_stock),
            "请检查期初库存与安全库存",
        )?;
        self.items.insert(
            sku.clone(),
            Item {
                sku: sku.clone(),
                name,
                on_hand: 0,
                reserved: 0,
                safety_stock,
            },
        );
        self.record(&sku, on_hand, 0, "期初建账", "")
    }

    fn adjust(&mut self, sku: &str, delta: i64, note: &str) -> Validation<()> {
        ensure(
            delta != 0 && (-MAX_QTY..=MAX_QTY).contains(&delta) && description_ok(note),
            "调整量需为非零整数，限正负 100 万，请填写原因",
        )?;
        ensure(
            self.item(sku)?.on_hand + self.incoming(sku) + delta <= MAX_STOCK,
            "现存与在途合计超过库存上限",
        )?;
        self.record(sku, delta, 0, "盘点调整", note)?;
        self.allocate()
    }

    // Whole orders only. An earlier waiting line retains priority for its SKU,
    // while orders for unrelated goods can still be filled.
    fn allocate(&mut self) -> Validation<()> {
        let mut queued = BTreeSet::new();
        for i in 0..self.orders.len() {
            let o = &self.orders[i];
            if o.status != Status::Waiting {
                continue;
            }
            let ready = o.lines.iter().all(|line| {
                !queued.contains(&line.sku)
                    && self
                        .items
                        .get(&line.sku)
                        .is_some_and(|item| item.on_hand - item.reserved >= line.qty)
            });
            if !ready {
                queued.extend(o.lines.iter().map(|line| line.sku.clone()));
                continue;
            }
            let number = o.number.clone();
            for line in o.lines.clone() {
                self.record(&line.sku, 0, line.qty, "订单预留", &number)?;
            }
            self.orders[i].status = Status::Reserved;
            self.orders[i].updated_at = now();
        }
        Ok(())
    }

    fn order(
        &mut self,
        number: String,
        mut lines: Vec<Line>,
        source: &str,
    ) -> Validation<Option<String>> {
        ensure(
            number_ok(&number) && (1..=32).contains(&lines.len()),
            "请填写订单号和 1 至 32 行物料",
        )?;
        lines.sort_by(|a, b| a.sku.cmp(&b.sku));
        ensure(
            !lines.windows(2).any(|w| w[0].sku == w[1].sku),
            "同一订单的重复物料请合并数量",
        )?;
        for line in &lines {
            check_qty(line.qty)?;
            self.item(&line.sku)?;
        }
        if let Some(old) = self.orders.iter().find(|o| o.number == number) {
            ensure(
                old.source == source && old.lines == lines,
                "订单号已使用且来源或明细不同",
            )?;
            return Ok(None);
        }
        let at = now();
        self.orders.push(Order {
            id: id(),
            number: number.clone(),
            source: source.into(),
            lines,
            status: Status::Waiting,
            created_at: at,
            updated_at: at,
        });
        self.allocate()?;
        let note = if self
            .orders
            .last()
            .is_some_and(|o| o.status == Status::Reserved)
        {
            "库存已预留"
        } else {
            "待齐料，尚未预留"
        };
        Ok(Some(format!("销售单 {number} · {note}")))
    }

    fn close_order(&mut self, order_id: &str, ship: bool) -> Validation<()> {
        let i = self
            .orders
            .iter()
            .position(|o| o.id == order_id)
            .ok_or("销售单不存在")?;
        let order = &self.orders[i];
        ensure(
            order.status == Status::Reserved || (!ship && order.status == Status::Waiting),
            "订单状态已变更，只有已预留订单可发货，已结束订单不能撤销",
        )?;
        if order.status == Status::Reserved {
            let number = order.number.clone();
            for line in order.lines.clone() {
                let (qty, reason) = if ship {
                    (-line.qty, "发货出库")
                } else {
                    (0, "取消释放")
                };
                self.record(&line.sku, qty, -line.qty, reason, &number)?;
            }
        }
        self.orders[i].status = if ship {
            Status::Shipped
        } else {
            Status::Cancelled
        };
        self.orders[i].updated_at = now();
        if !ship {
            self.allocate()?;
        }
        Ok(())
    }

    fn purchase(
        &mut self,
        number: String,
        sku: String,
        supplier: String,
        qty: i64,
    ) -> Validation<()> {
        check_qty(qty)?;
        ensure(
            number_ok(&number) && (supplier.is_empty() || description_ok(&supplier)),
            "请检查采购单号与供应商名称",
        )?;
        ensure(
            !self.purchases.iter().any(|p| p.number == number),
            "采购单号已存在",
        )?;
        ensure(
            self.item(&sku)?.on_hand + self.incoming(&sku) + qty <= MAX_STOCK,
            "在途与现存合计超过库存上限",
        )?;
        self.purchases.push(Purchase {
            id: id(),
            number,
            sku,
            supplier,
            qty,
            received: 0,
            cancelled: false,
            created_at: now(),
            receipts: BTreeMap::new(),
        });
        Ok(())
    }

    fn receive(&mut self, purchase_id: &str, receipt: String, qty: i64) -> Validation<bool> {
        check_qty(qty)?;
        ensure(number_ok(&receipt), "请填写有效的收货凭单号")?;
        let p = self
            .purchases
            .iter_mut()
            .find(|p| p.id == purchase_id)
            .ok_or("采购单不存在")?;
        if let Some(previous) = p.receipts.get(&receipt) {
            ensure(*previous == qty, "同一收货凭单的数量不一致")?;
            return Ok(false);
        }
        ensure(qty <= p.remaining(), "到货量超过采购未收数量或采购单已关闭")?;
        p.received += qty;
        p.receipts.insert(receipt.clone(), qty);
        let reference = format!("{} · {receipt}", p.number);
        let sku = p.sku.clone();
        self.record(&sku, qty, 0, "采购入库", &reference)?;
        self.allocate()?;
        Ok(true)
    }

    fn cancel_purchase(&mut self, purchase_id: &str) -> Validation<()> {
        let p = self
            .purchases
            .iter_mut()
            .find(|p| p.id == purchase_id)
            .ok_or("采购单不存在")?;
        ensure(p.remaining() > 0, "采购单已关闭或已收齐")?;
        p.cancelled = true;
        Ok(())
    }
}

pub fn snapshot(ledger: &Ledger) -> Value {
    let erp = &ledger.erp;
    let mut waiting = BTreeMap::<&str, i64>::new();
    let mut incoming = BTreeMap::<&str, i64>::new();
    for o in erp.orders.iter().filter(|o| o.status == Status::Waiting) {
        for line in &o.lines {
            *waiting.entry(&line.sku).or_default() += line.qty;
        }
    }
    for p in &erp.purchases {
        *incoming.entry(&p.sku).or_default() += p.remaining();
    }
    let mut items = Vec::new();
    let mut suggestions = Vec::new();
    for item in erp.items.values() {
        let sku = item.sku.as_str();
        let wanted = waiting.get(sku).copied().unwrap_or_default();
        let on_order = incoming.get(sku).copied().unwrap_or_default();
        let free = item.on_hand - item.reserved;
        let short = (wanted - free).max(0);
        let suggested = (wanted + item.safety_stock - free - on_order).max(0);
        let row = json!({"sku":sku,"name":item.name,"on_hand":item.on_hand,
            "reserved":item.reserved,"available":free,"safety_stock":item.safety_stock,
            "waiting":wanted,"incoming":on_order,"shortage":short,"suggested":suggested});
        if suggested > 0 {
            suggestions.push(row.clone());
        }
        items.push(row);
    }
    json!({"items":items,"suggestions":suggestions,
        "orders":erp.orders.iter().rev().collect::<Vec<_>>(),
        "purchases":erp.purchases.iter().rev().collect::<Vec<_>>(),
        "movements":erp.movements.iter().rev().take(200).collect::<Vec<_>>()})
}

#[cfg(test)]
mod tests;
