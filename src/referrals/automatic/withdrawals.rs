//! A simulated remittance is not a bank deposit. Project the complete set of
//! claims before allocating anything, including when evidence arrives late.
use super::{require, Contacts, Id, Statement, Validation, Windows, MAX_CENTS, MAX_RECORDS};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
enum Currency {
    #[serde(rename = "CNY")]
    Cny,
}

#[derive(Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
pub(super) struct Line {
    // An identifier from the withdrawal report, never a merchant order key.
    pub statement_oid: Id,
    pub order: Id,
    pub action: Id,
    pub source: Id,
    pub campaign_id: i64,
    pub action_tracker_id: i64,
    pub sale_cents: i64,
    pub earnings_cents: i64,
    pub cost_cents: i64,
    pub tax_cents: i64,
}

#[derive(Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
pub(super) struct Withdrawal {
    batch: Id,
    reference: Id,
    currency: Currency,
    gross_cents: i64,
    fee_cents: i64,
    pub lines: Vec<Line>,
}

impl Withdrawal {
    pub fn valid(&self) -> bool {
        (1..=100).contains(&self.lines.len())
            && (1..=MAX_CENTS).contains(&self.gross_cents)
            && (0..=MAX_CENTS).contains(&self.fee_cents)
            && self.lines.iter().all(|line| {
                (1..=MAX_CENTS).contains(&line.earnings_cents)
                    && (1..=MAX_CENTS).contains(&line.sale_cents)
                    && (0..=MAX_CENTS).contains(&line.cost_cents)
                    && (0..=MAX_CENTS).contains(&line.tax_cents)
            })
    }

    // Largest remainders, with a stable tiebreak independent of input order.
    // Both factors are bounded to 10^8 cents at ingestion.
    fn fees(&self) -> Vec<i64> {
        let mut fees = Vec::with_capacity(self.lines.len());
        let mut ranking = Vec::with_capacity(self.lines.len());
        for (i, line) in self.lines.iter().enumerate() {
            let weight = line.earnings_cents * self.fee_cents;
            fees.push(weight / self.gross_cents);
            ranking.push((
                std::cmp::Reverse(weight % self.gross_cents),
                &line.action,
                i,
            ));
        }
        ranking.sort_unstable();
        let extra = self.fee_cents - fees.iter().sum::<i64>();
        for (_, _, i) in ranking.into_iter().take(extra as usize) {
            fees[i] += 1;
        }
        fees
    }
}

#[derive(Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum Status {
    Pending,
    Booked,
    Returned,
}

#[derive(Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
pub(super) struct Bank {
    batch: Id,
    reference: Id,
    transaction: Id,
    currency: Currency,
    status: Status,
    pub credit_cents: i64,
}

#[derive(Clone, Copy)]
pub(super) struct Share<'a> {
    pub batch: &'a Id,
    pub at: i64,
    pub line: &'a Line,
    pub fee: i64,
}

#[derive(Default)]
struct Batch<'a> {
    detail: Option<(i64, &'a Withdrawal)>,
    bank: Option<&'a Bank>,
    first: Option<i64>,
    booked_at: Option<i64>,
}

#[derive(PartialEq, Eq)]
enum Role {
    Batch,
    Reference,
    Transaction,
}

#[derive(Default)]
pub(super) struct Book<'a> {
    batches: BTreeMap<&'a Id, Batch<'a>>,
    held: BTreeSet<&'a Id>,
    claims: BTreeMap<&'a Id, (&'a Id, Role)>,
    statement_oids: BTreeSet<&'a Id>,
    actions: BTreeMap<&'a Id, &'a Id>,
    orders: BTreeMap<&'a Id, &'a Id>,
    line_count: usize,
}

impl<'a> Book<'a> {
    pub fn uses(&self, id: &Id) -> bool {
        self.claims.contains_key(id)
            || self.statement_oids.contains(id)
            || self.actions.contains_key(id)
            || self.orders.contains_key(id)
    }

    fn claim(&mut self, batch: &'a Id, id: &'a Id, role: Role) {
        if let Some((owner, prior)) = self.claims.get(id) {
            if *owner != batch || *prior != role {
                self.held.extend([*owner, batch]);
            }
        } else {
            self.claims.insert(id, (batch, role));
        }
    }

    pub fn withdrawal(&mut self, at: i64, w: &'a Withdrawal) {
        self.claim(&w.batch, &w.batch, Role::Batch);
        self.claim(&w.batch, &w.reference, Role::Reference);
        self.line_count += w.lines.len();
        for line in &w.lines {
            self.statement_oids.insert(&line.statement_oid);
            for owner in [
                self.orders.insert(&line.order, &w.batch),
                self.actions.insert(&line.action, &w.batch),
            ]
            .into_iter()
            .flatten()
            {
                self.held.extend([owner, &w.batch]);
            }
        }
        let batch = self.batches.entry(&w.batch).or_default();
        if batch.detail.replace((at, w)).is_some() {
            self.held.insert(&w.batch);
        }
    }

    pub fn bank(&mut self, at: i64, b: &'a Bank) {
        self.claim(&b.batch, &b.batch, Role::Batch);
        self.claim(&b.batch, &b.reference, Role::Reference);
        self.claim(&b.batch, &b.transaction, Role::Transaction);
        let batch = self.batches.entry(&b.batch).or_default();
        batch.first.get_or_insert(at);
        if b.status == Status::Booked {
            batch.booked_at = Some(at);
        }
        if let Some(prev) = batch.bank.replace(b) {
            if prev.reference != b.reference
                || prev.transaction != b.transaction
                || prev.credit_cents != b.credit_cents
                || prev.status >= b.status
            {
                self.held.insert(&b.batch);
            }
        }
    }

    pub fn check_claims(
        &mut self,
        orders: &BTreeMap<&'a Id, Statement<'a>>,
        proofs: &BTreeMap<&'a Id, &'a Id>,
        conflicts: &mut BTreeSet<&'a Id>,
    ) -> Validation<()> {
        require(
            self.batches.len() <= MAX_RECORDS && self.line_count <= MAX_RECORDS * 2,
            "提现演练记录已达上限",
        )?;
        // Never allow the independent per-order receipt path to credit
        // either side of a disputed deposit.
        for (id, (batch, _)) in &self.claims {
            if let Some(order) = proofs.get(id) {
                self.held.insert(batch);
                conflicts.insert(order);
            }
        }
        for (order, batch) in &self.orders {
            if orders.get(order).is_some_and(Statement::has_receipt) {
                self.held.insert(batch);
                conflicts.insert(order);
            }
        }
        Ok(())
    }

    pub fn reconcile(
        mut self,
        orders: &mut BTreeMap<&'a Id, Statement<'a>>,
        conflicts: &BTreeSet<&'a Id>,
        visits: &BTreeSet<&'a Id>,
        windows: &Windows,
        contacts: &Contacts,
    ) -> Vec<Value> {
        for proof in visits {
            if let Some((owner, _)) = self.claims.get(proof) {
                self.held.insert(owner);
            }
        }
        self.batches
            .into_iter()
            .map(|(id, batch)| {
                let plan = if self.held.contains(id) {
                    Err("提现、流水或订单凭证重复或冲突".into())
                } else {
                    batch.plan(orders, conflicts, windows, contacts)
                };
                let mut allocations = Vec::new();
                let mut credit = 0;
                let (status, reason) = match plan {
                    Err(reason) => ("unverified", reason),
                    Ok(None) => ("awaiting_bank", "待独立银行入账凭证".into()),
                    Ok(Some(parts)) => {
                        for part in parts {
                            let line = part.line;
                            orders.get_mut(&line.order).expect("validated member").share =
                                Some(part);
                            credit += line.earnings_cents - part.fee;
                            allocations.push(json!({
                                "order":line.order,"source":line.source,"action":line.action,
                            "statement_oid":line.statement_oid,
                                "gross_cents":line.earnings_cents,"fee_cents":part.fee,
                                "received_cents":line.earnings_cents-part.fee,
                            }));
                        }
                        ("credited", String::new())
                    }
                };
                let detail = batch.detail.map(|(_, w)| w);
                json!({
                    "batch":id,"reference":detail.map(|w| &w.reference),
                    "bank_reference":batch.bank.map(|b| &b.reference),
                    "bank_status":batch.bank.map(|b| &b.status),
                    "bank_credit_cents":batch.bank.map(|b| b.credit_cents),
                    "transaction":batch.bank.map(|b|&b.transaction),"status":status,"reason":reason,
                    "credit_cents":credit,"gross_cents":detail.map(|w| w.gross_cents),
                    "fee_cents":detail.map(|w| w.fee_cents),"currency":"CNY",
                    "withdrawn_at":batch.detail.map(|(at,_)|at),"booked_at":batch.booked_at,
                    "allocations":allocations,
                })
            })
            .collect()
    }
}

impl<'a> Batch<'a> {
    fn plan(
        &self,
        orders: &BTreeMap<&'a Id, Statement<'a>>,
        conflicts: &BTreeSet<&'a Id>,
        windows: &Windows,
        contacts: &Contacts,
    ) -> Result<Option<Vec<Share<'a>>>, String> {
        let (at, w) = self.detail.ok_or("待提现批次明细")?;
        if w.fee_cents >= w.gross_cents
            || w.lines.iter().map(|l| l.earnings_cents).sum::<i64>() != w.gross_cents
        {
            return Err("提现总额、手续费或明细不符".into());
        }
        if let Some(b) = self.bank {
            if b.status == Status::Returned {
                return Err("款项已退回，待核对".into());
            }
            if b.reference != w.reference
                || b.currency != w.currency
                || b.credit_cents != w.gross_cents - w.fee_cents
                || self.first.is_some_and(|first| first < at)
            {
                return Err("银行与提现参考号、时间或金额不符".into());
            }
        }
        let mut parts = Vec::new();
        for (line, fee) in w.lines.iter().zip(w.fees()) {
            let problem = |reason: &str| format!("订单 {} · {reason}", line.order.0);
            if conflicts.contains(&line.order) {
                return Err(problem("订单凭证冲突"));
            }
            let order = orders.get(&line.order).ok_or_else(|| problem("待补订单"))?;
            let share = self.booked_at.map(|at| Share {
                batch: &w.batch,
                at,
                line,
                fee,
            });
            order
                .check_line(line, at, share, windows, contacts)
                .map_err(problem)?;
            if let Some(part) = share {
                parts.push(part);
            }
        }
        Ok(self.booked_at.map(|_| parts))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_cent_is_allocated_even_at_the_batch_limits() {
        let mut w = Withdrawal {
            batch: Id("sim-batch".into()),
            reference: Id("sim-reference".into()),
            currency: Currency::Cny,
            gross_cents: MAX_CENTS,
            fee_cents: 0,
            lines: (0..100)
                .map(|i| Line {
                    statement_oid: Id("sim-report-id".into()),
                    order: Id(format!("sim-sale-{i}")),
                    action: Id(format!("sim-action-{i}")),
                    source: Id("sim-source".into()),
                    campaign_id: 101,
                    action_tracker_id: 1,
                    sale_cents: MAX_CENTS,
                    earnings_cents: if i == 0 { MAX_CENTS - 4950 } else { i },
                    cost_cents: 0,
                    tax_cents: 0,
                })
                .collect(),
        };
        for fee in [0, 1, 99, 100, MAX_CENTS / 2, MAX_CENTS - 1] {
            w.fee_cents = fee;
            assert!(w.valid());
            let fees = w.fees();
            assert_eq!(fees.iter().sum::<i64>(), fee);
            for (line, part) in w.lines.iter().zip(&fees) {
                assert!((0..=line.earnings_cents).contains(part));
                assert!((part * w.gross_cents - fee * line.earnings_cents).abs() < w.gross_cents);
            }
            w.lines.reverse();
            assert!(w.fees().into_iter().eq(fees.into_iter().rev()));
        }
    }
}
