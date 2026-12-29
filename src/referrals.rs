//! Owner-only rehearsal. A bounded, append-only simulated statement is the
//! source of truth, never clicks, publishing receipts or local ERP payments.
use crate::{domain::Validation, engine::Engine, store::WRITE_FAILED};
use axum::{
    extract::{rejection::JsonRejection, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap};

const MAX_RECORDS: usize = 1000;
const END: i64 = 4_102_444_800;
const MAX_CENTS: i64 = 100_000_000;

mod automatic;

pub fn routes(automatic: bool) -> Router<Engine> {
    let routes = Router::new()
        .route("/api/referrals", get(show))
        .route("/api/referrals/import", post(import));
    if automatic {
        routes.merge(automatic::routes())
    } else {
        routes
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Batch {
    simulation: bool,
    as_of: i64,
    events: Vec<Event>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    as_of: i64,
    events: Vec<Event>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq, Ord, PartialOrd, Hash)]
#[serde(try_from = "String")]
struct Id(String);

impl TryFrom<String> for Id {
    type Error = &'static str;
    fn try_from(value: String) -> Result<Self, Self::Error> {
        if value.strip_prefix("sim-").is_some_and(|s| {
            (1..=36).contains(&s.len())
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"-_".contains(&b))
        }) {
            Ok(Id(value))
        } else {
            Err("仅支持模拟编号")
        }
    }
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
struct Event {
    at: i64,
    #[serde(flatten)]
    action: Action,
}

#[derive(Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Action {
    Inquiry {
        lead: Id,
        source: Id,
        qualified: bool,
        follow_up: i64,
    },
    Answer {
        lead: Id,
        follow_up: i64,
    },
    Decline {
        lead: Id,
        proof: Id,
    },
    Order {
        order: Id,
        lead: Option<Id>,
        source: Option<Id>,
        eligible: bool,
        amount_cents: i64,
        rate_bps: i64,
    },
    Review {
        order: Id,
        statement: Id,
        approved_cents: i64,
    },
    Payment {
        order: Id,
        receipt: Id,
        paid_cents: i64,
        cost_cents: i64,
        tax_cents: i64,
    },
    Refund {
        order: Id,
        proof: Id,
        refund_cents: i64,
    },
    Ticket {
        ticket: Id,
        order: Id,
        follow_up: i64,
    },
    Accept {
        ticket: Id,
        follow_up: i64,
    },
    FollowUp {
        ticket: Id,
        proof: Id,
    },
}
use Action::*;

impl Action {
    fn subject(&self) -> &Id {
        match self {
            Inquiry { lead, .. } | Answer { lead, .. } | Decline { lead, .. } => lead,
            Order { order, .. }
            | Review { order, .. }
            | Payment { order, .. }
            | Refund { order, .. } => order,
            Ticket { ticket, .. } | Accept { ticket, .. } | FollowUp { ticket, .. } => ticket,
        }
    }
}

#[derive(Serialize)]
struct Lead {
    lead: Id,
    source: Id,
    at: i64,
    qualified: bool,
    follow_up: i64,
    answered_at: Option<i64>,
    decision_due_at: Option<i64>,
    decision_at: Option<i64>,
    declined_proof: Option<Id>,
}

#[derive(Serialize)]
struct Case {
    ticket: Id,
    order: Id,
    at: i64,
    follow_up: i64,
    accepted_at: Option<i64>,
    closed_at: Option<i64>,
    proof: Option<Id>,
}

#[derive(Serialize, PartialEq)]
#[serde(rename_all = "snake_case")]
enum Status {
    Unverified,
    Excluded,
    Estimated,
    Approved,
    Paid,
    Refunded,
}

#[derive(Serialize, Default)]
struct Totals {
    estimated_cents: i64,
    approved_cents: i64,
    paid_cents: i64,
    net_cents: i64,
}

#[derive(Serialize)]
struct Purchase {
    order: Id,
    lead: Option<Id>,
    source: Option<Id>,
    at: i64,
    amount_cents: i64,
    rate_bps: i64,
    status: Status,
    #[serde(flatten)]
    amounts: Totals,
    statement: Option<Id>,
    reviewed_at: Option<i64>,
    receipt: Option<Id>,
    paid_at: Option<i64>,
    cost_cents: i64,
    tax_cents: i64,
    refunded_at: Option<i64>,
    proof: Option<Id>,
}

#[derive(Serialize)]
struct Reminder {
    id: Id,
    due_at: i64,
    resolved: bool,
}

#[derive(Default)]
struct Book {
    leads: BTreeMap<Id, Lead>,
    orders: BTreeMap<Id, Purchase>,
    tickets: BTreeMap<Id, Case>,
    proofs: BTreeSet<Id>,
    reminders: Vec<Reminder>,
}

fn require(ok: bool, message: &str) -> Validation<()> {
    if !ok {
        return Err(message.into());
    }
    Ok(())
}

impl Book {
    fn evidence(&mut self, id: &Id) -> Validation<()> {
        require(self.proofs.insert(id.clone()), "凭证已用于另一笔记录")
    }

    fn purchase(&mut self, id: &Id, at: i64) -> Validation<&mut Purchase> {
        self.orders
            .get_mut(id)
            .filter(|o| o.reviewed_at.unwrap_or(o.at) <= at)
            .ok_or_else(|| "厂商订单缺失或对账时间早于上一步".into())
    }

    fn apply(&mut self, event: &Event) -> Validation<()> {
        let at = event.at;
        let valid_due = |due: i64| require(due > at && due <= END, "请提供晚于事件时间的复查时间");
        match &event.action {
            Inquiry {
                lead,
                source,
                qualified,
                follow_up,
            } => {
                valid_due(*follow_up)?;
                require(!self.tickets.contains_key(lead), "咨询与工单编号须不同")?;
                self.leads.insert(
                    lead.clone(),
                    Lead {
                        lead: lead.clone(),
                        source: source.clone(),
                        at,
                        qualified: *qualified,
                        follow_up: *follow_up,
                        answered_at: None,
                        decision_due_at: None,
                        decision_at: None,
                        declined_proof: None,
                    },
                );
            }
            Answer { lead, follow_up } => {
                valid_due(*follow_up)?;
                let item = self.leads.get_mut(lead).ok_or("请先导入匿名咨询")?;
                require(at >= item.at, "答复早于咨询")?;
                item.answered_at = Some(at);
                item.decision_due_at = Some(*follow_up);
            }
            Decline { lead, proof } => {
                self.evidence(proof)?;
                let item = self.leads.get_mut(lead).ok_or("请先导入匿名咨询")?;
                require(
                    item.answered_at.is_some_and(|a| a <= at) && item.decision_at.is_none(),
                    "请先核对咨询答复和成交状态",
                )?;
                item.decision_at = Some(at);
                item.declined_proof = Some(proof.clone());
            }
            Order {
                order,
                lead,
                source,
                amount_cents,
                rate_bps,
                eligible,
            } => {
                require(
                    (1..=MAX_CENTS).contains(amount_cents) && (0..=10000).contains(rate_bps),
                    "请检查订单金额和佣金比例",
                )?;
                let referral = lead
                    .as_ref()
                    .and_then(|l| self.leads.get_mut(l))
                    .filter(|l| Some(&l.source) == source.as_ref() && l.declined_proof.is_none());
                let status = match referral {
                    Some(l) if l.answered_at.is_some_and(|t| t <= at) => {
                        l.decision_at = Some(l.decision_at.map_or(at, |old| old.min(at)));
                        if l.qualified && *eligible {
                            Status::Estimated
                        } else {
                            Status::Excluded
                        }
                    }
                    _ => Status::Unverified,
                };
                let mut amounts = Totals::default();
                if status == Status::Estimated {
                    amounts.estimated_cents = amount_cents * rate_bps / 10000;
                }
                self.orders.insert(
                    order.clone(),
                    Purchase {
                        order: order.clone(),
                        lead: lead.clone(),
                        source: source.clone(),
                        at,
                        amount_cents: *amount_cents,
                        rate_bps: *rate_bps,
                        status,
                        amounts,
                        statement: None,
                        reviewed_at: None,
                        receipt: None,
                        paid_at: None,
                        cost_cents: 0,
                        tax_cents: 0,
                        refunded_at: None,
                        proof: None,
                    },
                );
            }
            Review {
                order,
                statement,
                approved_cents,
            } => {
                self.evidence(statement)?;
                let o = self.purchase(order, at)?;
                require(
                    o.status == Status::Estimated
                        && (0..=o.amounts.estimated_cents).contains(approved_cents),
                    "仅已归因的合格订单可审核，核销额不能超过预计佣金",
                )?;
                o.statement = Some(statement.clone());
                o.reviewed_at = Some(at);
                o.amounts.approved_cents = *approved_cents;
                o.status = Status::Approved;
            }
            Payment {
                order,
                receipt,
                paid_cents,
                cost_cents,
                tax_cents,
            } => {
                self.evidence(receipt)?;
                let o = self.purchase(order, at)?;
                require(
                    o.status == Status::Approved
                        && *paid_cents > 0
                        && *paid_cents == o.amounts.approved_cents,
                    "须先核销并提供与审核额一致的入账记录",
                )?;
                require(
                    (0..=MAX_CENTS).contains(cost_cents) && (0..=MAX_CENTS).contains(tax_cents),
                    "请核对税费及成本",
                )?;
                o.receipt = Some(receipt.clone());
                o.paid_at = Some(at);
                o.cost_cents = *cost_cents;
                o.tax_cents = *tax_cents;
                o.amounts.paid_cents = *paid_cents;
                o.amounts.net_cents = paid_cents - cost_cents - tax_cents;
                o.status = Status::Paid;
            }
            Refund {
                order,
                proof,
                refund_cents,
            } => {
                self.evidence(proof)?;
                let o = self.purchase(order, at)?;
                require(
                    o.status != Status::Paid && o.amount_cents == *refund_cents,
                    "演练仅支持到账前全额退款",
                )?;
                o.amounts = Totals::default();
                o.refunded_at = Some(at);
                o.proof = Some(proof.clone());
                o.status = Status::Refunded;
            }
            Ticket {
                ticket,
                order,
                follow_up,
            } => {
                valid_due(*follow_up)?;
                require(!self.leads.contains_key(ticket), "咨询与工单编号须不同")?;
                require(
                    self.orders.get(order).is_some_and(|o| o.at <= at),
                    "售后缺少对应厂商订单",
                )?;
                self.tickets.insert(
                    ticket.clone(),
                    Case {
                        ticket: ticket.clone(),
                        order: order.clone(),
                        at,
                        follow_up: *follow_up,
                        accepted_at: None,
                        closed_at: None,
                        proof: None,
                    },
                );
            }
            Accept { ticket, follow_up } => {
                valid_due(*follow_up)?;
                let t = self.tickets.get_mut(ticket).ok_or("未找到售后工单")?;
                require(at >= t.at, "接手时间早于转交")?;
                remind(&mut self.reminders, ticket, t.follow_up, Some(at), at);
                t.accepted_at = Some(at);
                t.follow_up = *follow_up;
            }
            FollowUp { ticket, proof } => {
                self.evidence(proof)?;
                let t = self.tickets.get_mut(ticket).ok_or("未找到售后工单")?;
                require(
                    t.accepted_at.is_some_and(|a| a <= at),
                    "厂商确认接手后才能登记回访",
                )?;
                t.closed_at = Some(at);
                t.proof = Some(proof.clone());
            }
        }
        Ok(())
    }

    fn report(mut self, as_of: i64) -> Value {
        for l in self.leads.values() {
            remind(
                &mut self.reminders,
                &l.lead,
                l.follow_up,
                l.answered_at,
                as_of,
            );
            if let Some(due) = l.decision_due_at {
                remind(&mut self.reminders, &l.lead, due, l.decision_at, as_of);
            }
        }
        for t in self.tickets.values() {
            remind(
                &mut self.reminders,
                &t.ticket,
                t.follow_up,
                t.closed_at,
                as_of,
            );
        }
        let mut totals = Totals::default();
        for o in self.orders.values() {
            totals.estimated_cents += o.amounts.estimated_cents;
            totals.approved_cents += o.amounts.approved_cents;
            totals.paid_cents += o.amounts.paid_cents;
            totals.net_cents += o.amounts.net_cents;
        }
        json!({"simulation":true,"as_of":as_of,"totals":totals,
            "leads":self.leads.into_values().collect::<Vec<_>>(),
            "orders":self.orders.into_values().collect::<Vec<_>>(),
            "tickets":self.tickets.into_values().collect::<Vec<_>>(),
            "reminders":self.reminders})
    }
}

// Reminders are projections of one obligation per stage. Reading or advancing
// the simulation never queues another notification or contacts a customer.
fn remind(list: &mut Vec<Reminder>, id: &Id, due_at: i64, resolved: Option<i64>, clock: i64) {
    if resolved.unwrap_or(clock) >= due_at {
        list.push(Reminder {
            id: id.clone(),
            due_at,
            resolved: resolved.is_some(),
        });
    }
}

impl Journal {
    fn replay(&mut self, batch: Option<Batch>) -> Validation<Value> {
        let mut seen = HashMap::new();
        let mut book = Book::default();
        let mut apply = |event: &Event| -> Validation<bool> {
            let key = (
                std::mem::discriminant(&event.action),
                event.action.subject().clone(),
            );
            if let Some(old) = seen.get(&key) {
                require(old == event, "同一业务编号的事件内容冲突")?;
                return Ok(false);
            }
            // Limit new records, never the answer, payment or follow-up of an
            // existing one. Each subject admits at most three distinct actions.
            if matches!(event.action, Inquiry { .. } | Order { .. } | Ticket { .. }) {
                require(
                    book.leads.len() + book.orders.len() + book.tickets.len() < MAX_RECORDS,
                    "演练记录已达上限",
                )?;
            }
            book.apply(event)?;
            seen.insert(key, event.clone());
            Ok(true)
        };
        for event in &self.events {
            apply(event)?;
        }
        if let Some(batch) = batch {
            require(
                batch.simulation && (1..=END).contains(&batch.as_of) && batch.events.len() <= 100,
                "仅接受带模拟时间的演练对账单，每次最多 100 条",
            )?;
            self.as_of = self.as_of.max(batch.as_of);
            for event in batch.events {
                require(
                    (1..=batch.as_of).contains(&event.at),
                    "事件时间超出模拟范围",
                )?;
                if apply(&event)? {
                    self.events.push(event);
                }
            }
        }
        Ok(book.report(self.as_of))
    }
}

fn process(engine: Engine, batch: Option<Batch>) -> Response {
    let result = engine.store.referral_demo(|saved| {
        let mut journal = match saved {
            None => Journal::default(),
            Some(s) => serde_json::from_str::<Journal>(s)
                .map_err(|_| "无法读取模拟对账单，原记录已保留")?,
        };
        let before = (journal.as_of, journal.events.len());
        let report = journal.replay(batch)?;
        let changed = if before != (journal.as_of, journal.events.len()) {
            Some(serde_json::to_string(&journal).map_err(|_| WRITE_FAILED)?)
        } else {
            None
        };
        Ok((report, changed))
    });
    match result {
        Ok(value) => Json(value).into_response(),
        Err(msg) => (StatusCode::BAD_REQUEST, Json(json!({"error":msg}))).into_response(),
    }
}

async fn show(State(engine): State<Engine>) -> Response {
    process(engine, None)
}

async fn import(
    State(engine): State<Engine>,
    body: Result<Json<Batch>, JsonRejection>,
) -> Response {
    let Ok(Json(batch)) = body else {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"请检查对账单字段，仅使用 sim- 开头的匿名编号"})),
        )
            .into_response();
    };
    if engine.bridges.sensitive(&json!(batch.events)) {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":"请移除连接凭证"})),
        )
            .into_response();
    }
    process(engine, Some(batch))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn simulation(events: Value) -> Batch {
        serde_json::from_value(json!({"simulation":true,"as_of":100,"events":events})).unwrap()
    }

    #[test]
    fn separate_estimate_review_cash_and_expenses_to_the_cent() {
        let statement = json!([
            {"type":"inquiry","at":1,"lead":"sim-l","source":"sim-post","qualified":true,"follow_up":8},
            {"type":"answer","at":2,"lead":"sim-l","follow_up":9},
            {"type":"order","at":3,"lead":"sim-l","source":"sim-post","order":"sim-o",
                "eligible":true,"amount_cents":199,"rate_bps":3333},
            {"type":"review","at":4,"order":"sim-o","statement":"sim-s","approved_cents":65},
            {"type":"payment","at":5,"order":"sim-o","receipt":"sim-r","paid_cents":65,
                "cost_cents":64,"tax_cents":3}
        ]);
        let mut journal = Journal::default();
        let report = journal.replay(Some(simulation(statement))).unwrap();
        assert_eq!(
            report["totals"],
            json!({"estimated_cents":66,"approved_cents":65,"paid_cents":65,"net_cents":-2})
        );
        for amount in [1, 199] {
            let refund = json!([{"type":"refund","at":6,"order":"sim-o","proof":"sim-refund","refund_cents":amount}]);
            assert!(journal.replay(Some(simulation(refund))).is_err());
        }
        assert_eq!(report, journal.replay(None).unwrap());
    }

    #[test]
    fn admission_limit_still_allows_follow_up_and_exact_replays() {
        let mut journal = Journal::default();
        let inquiry = |i| {
            json!({"type":"inquiry","at":1,"lead":format!("sim-{i}"),
            "source":"sim-post","qualified":true,"follow_up":120})
        };
        for offset in (0..MAX_RECORDS).step_by(100) {
            let events: Vec<_> = (offset..offset + 100).map(inquiry).collect();
            journal.replay(Some(simulation(json!(events)))).unwrap();
        }
        assert!(journal
            .replay(Some(simulation(json!([inquiry(MAX_RECORDS)]))))
            .is_err());
        let report = journal
            .replay(Some(simulation(json!([inquiry(0)]))))
            .unwrap();
        assert_eq!(report["leads"].as_array().unwrap().len(), MAX_RECORDS);
        let answer = json!([{"type":"answer","at":10,"lead":"sim-0","follow_up":110}]);
        let updated = journal.replay(Some(simulation(answer))).unwrap();
        assert_eq!(updated["leads"][0]["answered_at"], 10);
    }
}
