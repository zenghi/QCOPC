//! Local merchant simulator. Never infer an order from a click or a post.
//! Immutable evidence is projected by business time, not delivery order.
use super::{remind, require, Case, Id, Lead, END, MAX_CENTS, MAX_RECORDS};
use crate::{
    domain::{Ledger, Status, Validation},
    engine::Engine,
    store::WRITE_FAILED,
};
use axum::{
    extract::{rejection::JsonRejection, State},
    http::StatusCode,
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

mod partner;
mod receipt_reviews;
mod settlement;
mod source_costs;
mod statements;
mod withdrawals;
use settlement::{Sources, Statement};

pub(super) fn routes() -> Router<Engine> {
    Router::new()
        .route("/api/referrals/auto", get(report))
        .route("/api/referrals/events", post(deliver))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Delivery {
    simulation: bool,
    as_of: i64,
    events: Vec<Event>,
    statement: Option<statements::Manifest>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Stream {
    as_of: i64,
    events: BTreeSet<Event>,
    #[serde(default)]
    statements: statements::Feed,
}

#[derive(Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
struct Event {
    at: i64,
    #[serde(flatten)]
    fact: Fact,
}

// Keep prerequisites before dependents for events with equal timestamps.
#[derive(Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
enum Fact {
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
    Attribution {
        order: Id,
        source: Id,
        lead: Option<Id>,
        proof: Id,
    },
    Partner {
        action: partner::Action,
        lead: Option<Id>,
    },
    Placed {
        order: Id,
        amount_cents: i64,
    },
    Paid {
        order: Id,
        payment: Id,
        paid_cents: i64,
        eligible: bool,
        rate_bps: i64,
    },
    Review {
        order: Id,
        statement: Id,
        approved_cents: i64,
    },
    Payout {
        order: Id,
        payout: Id,
        payout_cents: i64,
    },
    Received {
        order: Id,
        receipt: Id,
        received_cents: i64,
        cost_cents: i64,
        tax_cents: i64,
    },
    Refund {
        order: Id,
        proof: Id,
        refund_cents: i64,
    },
    Reversal {
        order: Id,
        proof: Id,
        reversal_cents: i64,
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
    Withdrawal(withdrawals::Withdrawal),
    Bank(withdrawals::Bank),
    SourceCost(source_costs::Charge),
    CostAllocation(source_costs::Allocation),
}
use Fact::*;

impl Event {
    fn validate(&self, clock: i64) -> Validation<()> {
        require((1..=clock).contains(&self.at), "事件发生时间超出模拟时钟")?;
        let positive = |c: &i64| (1..=MAX_CENTS).contains(c);
        let money = |c: &i64| (0..=MAX_CENTS).contains(c);
        let valid = match &self.fact {
            Inquiry { follow_up, .. }
            | Answer { follow_up, .. }
            | Ticket { follow_up, .. }
            | Accept { follow_up, .. } => *follow_up > self.at && *follow_up <= END,
            Partner { action, .. } => action.supported(),
            Placed { amount_cents, .. } => positive(amount_cents),
            Paid {
                paid_cents,
                rate_bps,
                ..
            } => positive(paid_cents) && (0..=10000).contains(rate_bps),
            Review { approved_cents, .. } => money(approved_cents),
            Payout { payout_cents, .. } => positive(payout_cents),
            Received {
                received_cents,
                cost_cents,
                tax_cents,
                ..
            } => positive(received_cents) && money(cost_cents) && money(tax_cents),
            Withdrawal(w) => w.valid(),
            Bank(b) => positive(&b.credit_cents),
            SourceCost(c) => money(&c.amount_cents),
            CostAllocation(a) => money(&a.allocated_cents),
            Refund { refund_cents, .. } => positive(refund_cents),
            Reversal { reversal_cents, .. } => positive(reversal_cents),
            Attribution { .. } | FollowUp { .. } => true,
        };
        require(valid, "请检查金额、佣金比例或复查时间")
    }
}

type Windows = BTreeMap<Id, (i64, i64)>;
type Deadlines<'a> = BTreeMap<&'a str, i64>;
fn windows(ledger: &Ledger, deadlines: &Deadlines) -> Windows {
    ledger
        .jobs
        .iter()
        .filter(|j| j.status == Status::Published && j.receipt == format!("sim-{}", j.id))
        .filter_map(|j| {
            Some((
                Id(j.receipt.clone()),
                (
                    j.sim_published_at.unwrap_or(j.updated_at),
                    *deadlines.get(j.goal_id.as_str())?,
                ),
            ))
        })
        .collect()
}
fn in_window(w: &Windows, source: &Id, at: i64) -> bool {
    w.get(source)
        .is_some_and(|(start, end)| (*start..*end).contains(&at))
}

#[derive(Default)]
struct Contacts {
    leads: BTreeMap<Id, Lead>,
    tickets: BTreeMap<Id, Case>,
    reminders: Vec<super::Reminder>,
}

#[derive(Default)]
struct Visits<'a> {
    proofs: BTreeSet<&'a Id>,
    disputed: BTreeSet<&'a Event>,
}

struct Projection<'a> {
    report: Value,
    conflicting_evidence: BTreeSet<&'a Event>,
}

impl Contacts {
    fn apply(&mut self, e: &Event, placed: &BTreeMap<&Id, i64>) -> Validation<()> {
        let at = e.at;
        match &e.fact {
            Inquiry {
                lead,
                source,
                qualified,
                follow_up,
            } => {
                self.leads.insert(
                    lead.clone(),
                    Lead {
                        lead: lead.clone(),
                        source: source.clone(),
                        qualified: *qualified,
                        at,
                        follow_up: *follow_up,
                        answered_at: None,
                        decision_due_at: None,
                        decision_at: None,
                        declined_proof: None,
                    },
                );
            }
            Answer { lead, follow_up } => {
                if let Some(l) = self.leads.get_mut(lead) {
                    l.answered_at = Some(at);
                    l.decision_due_at = Some(*follow_up);
                }
            }
            Ticket {
                ticket,
                order,
                follow_up,
            } => {
                self.tickets.insert(
                    ticket.clone(),
                    Case {
                        order: order.clone(),
                        ticket: ticket.clone(),
                        at,
                        follow_up: *follow_up,
                        accepted_at: None,
                        closed_at: None,
                        proof: None,
                    },
                );
            }
            Accept { ticket, follow_up } => {
                if let Some(t) = self
                    .tickets
                    .get_mut(ticket)
                    .filter(|t| placed.get(&t.order).is_some_and(|time| *time <= t.at))
                {
                    remind(&mut self.reminders, ticket, t.follow_up, Some(at), at);
                    t.accepted_at = Some(at);
                    t.follow_up = *follow_up;
                }
            }
            FollowUp { ticket, proof } => {
                if let Some(t) = self
                    .tickets
                    .get_mut(ticket)
                    .filter(|t| t.accepted_at.is_some())
                {
                    t.proof = Some(proof.clone());
                    t.closed_at = Some(at);
                }
            }
            _ => return Err("未知跟进事件".into()),
        }
        Ok(())
    }

    fn reconcile<'a>(
        &mut self,
        events: Vec<&'a Event>,
        placed: &BTreeMap<&Id, i64>,
        proofs: &BTreeMap<&Id, &Id>,
    ) -> Validation<Visits<'a>> {
        let mut contact_ids = std::collections::HashSet::new();
        let mut visits = Visits::default();
        let mut follow_ups = Vec::new();
        let mut visited_tickets = BTreeSet::new();
        let mut repeated_tickets = BTreeSet::new();
        let mut repeated_proofs = BTreeSet::new();
        for event in events {
            let subject = match &event.fact {
                Answer { lead, .. } if !self.leads.contains_key(lead) => continue,
                Accept { ticket, .. } if !self.tickets.contains_key(ticket) => continue,
                FollowUp { ticket, proof } => {
                    if self
                        .tickets
                        .get(ticket)
                        .is_some_and(|t| t.accepted_at.is_some())
                    {
                        follow_ups.push((ticket, proof, event));
                        if !visited_tickets.insert(ticket) {
                            repeated_tickets.insert(ticket);
                        }
                        if !visits.proofs.insert(proof) {
                            repeated_proofs.insert(proof);
                        }
                    }
                    continue;
                }
                Inquiry { lead, .. } | Answer { lead, .. } => lead,
                Ticket { ticket, .. } | Accept { ticket, .. } => ticket,
                _ => unreachable!(),
            };
            require(
                contact_ids.insert((std::mem::discriminant(&event.fact), subject)),
                "跟进事件冲突",
            )?;
            self.apply(event, placed)?;
        }
        // A shared proof must not close either ticket. Preserve the accepted
        // handoff and reserve all proof IDs, even the ones awaiting review.
        for (ticket, proof, event) in follow_ups {
            if repeated_tickets.contains(ticket)
                || repeated_proofs.contains(proof)
                || proofs.contains_key(proof)
            {
                visits.disputed.insert(event);
            } else {
                self.apply(event, placed)?;
            }
        }
        require(
            self.tickets.keys().all(|id| !self.leads.contains_key(id)),
            "咨询与工单须用不同编号",
        )?;
        Ok(visits)
    }

    fn check_due(&mut self, clock: i64, reviews: &[receipt_reviews::Review]) {
        let held: BTreeSet<_> = reviews
            .iter()
            .flat_map(|r| r.orders.iter().filter_map(|o| o.lead))
            .collect();
        for l in self.leads.values() {
            remind(
                &mut self.reminders,
                &l.lead,
                l.follow_up,
                l.answered_at,
                clock,
            );
            // Keep the reply SLA and all after-sale work independent of a
            // payment. Suppress only the outstanding decision reminder.
            if l.decision_at.is_none() && held.contains(&l.lead) {
                continue;
            }
            if let Some(due) = l.decision_due_at {
                remind(&mut self.reminders, &l.lead, due, l.decision_at, clock);
            }
        }
        for t in self.tickets.values() {
            remind(
                &mut self.reminders,
                &t.ticket,
                t.follow_up,
                t.closed_at,
                clock,
            );
        }
    }
}

impl Stream {
    fn load(saved: Option<&str>) -> Validation<Self> {
        match saved {
            None => Ok(Self::default()),
            Some(s) => serde_json::from_str(s).map_err(|_| "模拟记录无法读取，原记录已保留".into()),
        }
    }

    fn merge(&mut self, delivery: Delivery, target: &str) -> Validation<()> {
        require(
            delivery.simulation
                && (1..=END).contains(&delivery.as_of)
                && delivery.events.len() <= 100,
            "请检查演练标志、时钟与批次大小",
        )?;
        if let Some(manifest) = delivery.statement {
            self.statements.queue(manifest, delivery.as_of, target)?;
            // Announcing a statement is not a tick of the business clock.
            if delivery.events.is_empty() {
                return Ok(());
            }
        }
        // A child may be delivered first. Reject impossible timestamps if
        // the parent is already known, including parents in this same batch.
        let mut queries = BTreeMap::new();
        let mut tickets = BTreeMap::new();
        let mut accepted = BTreeMap::new();
        for event in self.events.iter().chain(&delivery.events) {
            match &event.fact {
                Inquiry { lead, .. } => queries.insert(lead, event.at),
                Ticket { ticket, .. } => tickets.insert(ticket, event.at),
                Accept { ticket, .. } => accepted.insert(ticket, event.at),
                _ => None,
            };
        }
        for event in &delivery.events {
            if self.events.contains(event) {
                continue;
            }
            let parent = match &event.fact {
                Answer { lead, .. } => queries.get(lead),
                Accept { ticket, .. } => tickets.get(ticket),
                FollowUp { ticket, .. } => accepted.get(ticket),
                _ => None,
            };
            require(
                parent.is_none_or(|time| *time <= event.at),
                "跟进时间早于上一步",
            )?;
        }
        self.as_of = self.as_of.max(delivery.as_of);
        for mut event in delivery.events {
            event.validate(delivery.as_of)?;
            if let Withdrawal(w) = &mut event.fact {
                // Provider row order is not evidence of another payment.
                w.lines.sort_unstable();
                // An overlapping report page can replay one identical row.
                // Changed values still conflict and totals must reconcile.
                w.lines.dedup();
            }
            self.events.insert(event);
        }
        require(
            self.events.len() <= MAX_RECORDS * 16,
            "模拟事件过多，请改用新的隔离目录",
        )
    }

    // Older versions ignored visits once a settlement document conflicted.
    // Keep those journals readable, but reject any newly conflicting evidence.
    fn checked_report(
        &self,
        ledger: &Ledger,
        engine: &Engine,
        saved: Option<&str>,
    ) -> Validation<Value> {
        let next = self.project(ledger, engine)?;
        if !next.conflicting_evidence.is_empty() {
            let previous = Self::load(saved)?;
            let old = previous.project(ledger, engine)?;
            require(
                next.conflicting_evidence
                    .is_subset(&old.conflicting_evidence),
                "回访凭证重复或冲突",
            )?;
        }
        Ok(next.report)
    }

    fn project(&self, ledger: &Ledger, engine: &Engine) -> Validation<Projection<'_>> {
        let deadlines: Deadlines = ledger
            .goals
            .iter()
            .filter_map(|g| Some((g.id.as_str(), g.plan.publish_until?)))
            .collect();
        let windows = windows(ledger, &deadlines);
        let mut contacts = Contacts::default();
        let mut orders = BTreeMap::<&Id, Statement>::new();
        let mut withdrawals = withdrawals::Book::default();
        let mut costs = source_costs::Book::default();
        let mut proofs = BTreeMap::new();
        let mut documents = Vec::new();
        let mut snapshots = BTreeSet::new();
        let mut contact_events = Vec::new();
        let mut placed = BTreeMap::new();
        for event in &self.events {
            let (order, proof) = match &event.fact {
                Placed { order, .. } => {
                    placed.insert(order, event.at);
                    (order, None)
                }
                Partner { action, .. } => {
                    // Repeated states of one conversion share its proof. The
                    // statement still checks all immutable snapshot fields.
                    let first = snapshots.insert((&action.oid, &action.id));
                    (&action.oid, first.then_some(&action.id))
                }
                Paid { order, payment, .. } => (order, Some(payment)),
                Attribution { order, proof, .. }
                | Refund { order, proof, .. }
                | Reversal { order, proof, .. } => (order, Some(proof)),
                Review {
                    order, statement, ..
                } => (order, Some(statement)),
                Payout { order, payout, .. } => (order, Some(payout)),
                Received { order, receipt, .. } => (order, Some(receipt)),
                Withdrawal(w) => {
                    withdrawals.withdrawal(event.at, w);
                    continue;
                }
                Bank(b) => {
                    withdrawals.bank(event.at, b);
                    continue;
                }
                SourceCost(c) => {
                    costs.charge(c);
                    continue;
                }
                CostAllocation(a) => {
                    costs.allocation(a);
                    continue;
                }
                _ => {
                    contact_events.push(event);
                    continue;
                }
            };
            orders.entry(order).or_default().add(event);
            if let Some(id) = proof {
                documents.push((id, event));
                if let Some(previous) = proofs.insert(id, order) {
                    // The same ID can be a checkout proof on one order
                    // and a settlement document on another.
                    for owner in [previous, order] {
                        orders.get_mut(owner).expect("indexed order").dispute(id);
                    }
                }
            }
        }
        withdrawals.check_claims(&mut orders, &proofs)?;
        // Conflicting vendor orders cannot transfer responsibility. An
        // orphan received before its prerequisite must not consume the
        // visit proof or block a later, correctly timed follow-up.
        placed.retain(|order, _| !orders[order].checkout_conflict);
        let visits = contacts.reconcile(contact_events, &placed, &proofs)?;
        require(
            orders.len() + contacts.tickets.len() + contacts.leads.len() <= MAX_RECORDS,
            "演练记录已达上限",
        )?;
        let mut sources = Sources::default();
        for source in windows.keys() {
            sources.entry(source.clone()).or_default();
        }
        for l in contacts.leads.values() {
            if l.qualified && in_window(&windows, &l.source, l.at) {
                sources.entry(l.source.clone()).or_default().qualified_leads += 1;
            }
        }
        // A conflicting expense must never invalidate a bank receipt, a
        // visit or a sale. Hold only the expense projection for review.
        costs.check_proofs(|id| {
            proofs.contains_key(id)
                || visits.proofs.contains(id)
                || self.statements.contains(id)
                || withdrawals.uses(id)
                || windows.contains_key(id)
                || orders.contains_key(id)
                || contacts.leads.contains_key(id)
                || contacts.tickets.contains_key(id)
        })?;
        let withdrawals = withdrawals.reconcile(&mut orders, &visits.proofs, &windows, &contacts);
        let reviews = receipt_reviews::project(engine, ledger, &deadlines, &orders, &contacts);
        let mut rows = Vec::new();
        for (id, statement) in orders {
            rows.push(statement.row(id, &windows, &mut contacts, &mut sources));
        }
        contacts.check_due(self.as_of, &reviews);
        let (sources, source_totals) = costs.report(sources);
        let report = json!({"simulation":true,"as_of":self.as_of,"orders":rows,"sources":sources,
            "source_totals":source_totals,
            "leads":contacts.leads.into_values().collect::<Vec<_>>(),
            "tickets":contacts.tickets.into_values().collect::<Vec<_>>(),
            "statement_sync":self.statements.status(),"withdrawals":withdrawals,
            "visit_reviews":visits.disputed,"receipt_reviews":reviews,"reminders":contacts.reminders});
        let mut conflicting_evidence = visits.disputed;
        conflicting_evidence.extend(
            documents
                .into_iter()
                .filter_map(|(id, e)| visits.proofs.contains(id).then_some(e)),
        );
        Ok(Projection {
            report,
            conflicting_evidence,
        })
    }
}

fn process(engine: Engine, delivery: Option<Delivery>) -> Response {
    let push = delivery.is_some();
    let wake = delivery.as_ref().is_some_and(|d| d.statement.is_some());
    let result = engine.store.vendor_demo(|ledger, saved| {
        let mut stream = Stream::load(saved)?;
        let version = |s: &Stream| (s.as_of, s.events.len(), s.statements.count());
        let before = version(&stream);
        if let Some(data) = delivery {
            stream.merge(data, &engine.target)?;
        }
        let report = if push {
            stream.checked_report(ledger, &engine, saved)?
        } else {
            stream.project(ledger, &engine)?.report
        };
        let update = if before != version(&stream) {
            Some(serde_json::to_string(&stream).map_err(|_| WRITE_FAILED)?)
        } else {
            None
        };
        Ok((
            if push {
                json!({"accepted":true})
            } else {
                report
            },
            update,
        ))
    });
    match result {
        Ok(v) => {
            if wake {
                engine.statement_wake.notify_one();
            }
            Json(v).into_response()
        }
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error":e}))).into_response(),
    }
}
async fn report(State(engine): State<Engine>) -> Response {
    process(engine, None)
}
async fn deliver(
    State(engine): State<Engine>,
    data: Result<Json<Delivery>, JsonRejection>,
) -> Response {
    if let Ok(Json(batch)) = data {
        if !engine
            .bridges
            .sensitive(&json!((&batch.events, &batch.statement)))
        {
            return process(engine, Some(batch));
        }
    }
    (
        StatusCode::BAD_REQUEST,
        Json(json!({"error":"仅接受有效的匿名模拟厂商事件"})),
    )
        .into_response()
}
