//! Project a simulated vendor statement from immutable, distinct facts.
//! A reversal is money returned to the vendor. A refund alone never proves it.
use super::partner::{Action, ActionState};
use super::withdrawals::{Line, Share};
use super::{in_window, Contacts, Event, Fact::*, Id, Windows};
use serde::Serialize;
use serde_json::{json, Value};
use std::collections::BTreeMap;

pub(super) type Sources = BTreeMap<Id, Summary>;
#[derive(Default, Serialize)]
pub(super) struct Summary {
    pub qualified_leads: usize,
    orders: usize,
    direct: usize,
    assisted: usize,
    path_pending: usize,
    #[serde(flatten)]
    money: Money,
    // Only expenses already deducted from verified receipts can overlap
    // with production costs, including shares of a batch deposit.
    #[serde(skip)]
    pub(super) order_costs: BTreeMap<Id, i64>,
}

#[derive(Default, Serialize)]
struct Money {
    estimated_cents: i64,
    approved_cents: i64,
    disbursed_cents: i64,
    received_cents: i64,
    fee_cents: i64,
    refunded_cents: i64,
    reversed_cents: i64,
    outstanding_cents: i64,
    cost_cents: i64,
    tax_cents: i64,
    net_cents: i64,
}
#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
enum PurchasePath {
    Direct,
    Assisted,
    Pending,
}

impl Summary {
    pub(super) fn cash(&self) -> i64 {
        self.money.received_cents - self.money.reversed_cents
    }

    pub(super) fn net(&self) -> i64 {
        self.money.net_cents
    }

    fn add(&mut self, id: &Id, m: &Money, path: PurchasePath) {
        if m.cost_cents > 0 {
            self.order_costs.insert(id.clone(), m.cost_cents);
        }
        self.orders += 1;
        match path {
            PurchasePath::Direct => self.direct += 1,
            PurchasePath::Assisted => self.assisted += 1,
            PurchasePath::Pending => self.path_pending += 1,
        }
        let sum = &mut self.money;
        sum.estimated_cents += m.estimated_cents;
        sum.approved_cents += m.approved_cents;
        sum.disbursed_cents += m.disbursed_cents;
        sum.received_cents += m.received_cents;
        sum.fee_cents += m.fee_cents;
        sum.refunded_cents += m.refunded_cents;
        sum.reversed_cents += m.reversed_cents;
        sum.outstanding_cents += m.outstanding_cents;
        sum.cost_cents += m.cost_cents;
        sum.tax_cents += m.tax_cents;
        sum.net_cents += m.net_cents;
    }
}

#[derive(Default)]
pub(super) struct Statement<'a> {
    pub(super) checkout_conflict: bool,
    pub(super) settlement_conflict: bool,
    placed: Option<i64>,
    amount: i64,
    paid: Option<i64>,
    paid_amount: i64,
    payment: Option<&'a Id>,
    eligible: bool,
    rate: i64,
    link: Option<i64>,
    lead: Option<&'a Id>,
    source: Option<&'a Id>,
    proof: Option<&'a Id>,
    action: Option<&'a Action>,
    reviews: Vec<Entry<'a>>,
    payouts: Vec<Entry<'a>>,
    receipts: Vec<Entry<'a>>,
    pub(super) share: Option<Share<'a>>,
    cost: i64,
    tax: i64,
    refunds: Vec<Entry<'a>>,
    reversals: Vec<Entry<'a>>,
}
#[derive(Clone, Copy, Serialize)]
struct Entry<'a> {
    at: i64,
    id: &'a Id,
    cents: i64,
}

// Never select a winner by timestamp or lexical document order.
fn single<'a>(entries: &[Entry<'a>]) -> Option<Entry<'a>> {
    match entries {
        [one] => Some(*one),
        _ => None,
    }
}

impl<'a> Statement<'a> {
    pub(super) fn dispute(&mut self, id: &Id) {
        if self.proof == Some(id)
            || self.payment == Some(id)
            || self.action.is_some_and(|a| &a.id == id)
        {
            self.checkout_conflict = true;
        } else {
            self.settlement_conflict = true;
        }
    }

    pub(super) fn add(&mut self, event: &'a Event) {
        let at = event.at;
        let entry = |id, cents| Entry { at, id, cents };
        match &event.fact {
            Placed { amount_cents, .. } => {
                self.amount = *amount_cents;
                self.checkout_conflict |= self.placed.replace(at).is_some();
            }
            Paid {
                payment,
                paid_cents,
                eligible,
                rate_bps,
                ..
            } => {
                self.paid_amount = *paid_cents;
                self.payment = Some(payment);
                self.eligible = *eligible;
                self.rate = *rate_bps;
                self.checkout_conflict |= self.paid.replace(at).is_some();
            }
            Attribution {
                source,
                lead,
                proof,
                ..
            } => {
                let duplicate = self.proof.replace(proof).is_some();
                self.checkout_conflict |= duplicate || self.merge_source(at, source, lead.as_ref());
            }
            Partner { action, lead } => {
                let changed = self.action.is_some_and(|prev| {
                    prev.id != action.id
                        || (prev.state != ActionState::Reversed
                            && action.state != ActionState::Reversed
                            && (prev.amount != action.amount || prev.payout != action.payout))
                });
                if self.action.is_none_or(|prev| action.state > prev.state) {
                    self.action = Some(action);
                }
                self.checkout_conflict |=
                    changed || self.merge_source(at, &action.sub_id1, lead.as_ref());
            }
            Review {
                statement,
                approved_cents,
                ..
            } => {
                self.reviews.push(entry(statement, *approved_cents));
                self.settlement_conflict |= self.reviews.len() > 1;
            }
            Payout {
                payout,
                payout_cents,
                ..
            } => {
                self.payouts.push(entry(payout, *payout_cents));
                self.settlement_conflict |= self.payouts.len() > 1;
            }
            Received {
                receipt,
                received_cents,
                cost_cents,
                tax_cents,
                ..
            } => {
                self.cost = *cost_cents;
                self.tax = *tax_cents;
                self.receipts.push(entry(receipt, *received_cents));
                self.settlement_conflict |= self.receipts.len() > 1;
            }
            Refund {
                proof,
                refund_cents,
                ..
            } => {
                self.refunds.push(entry(proof, *refund_cents));
            }
            Reversal {
                proof,
                reversal_cents,
                ..
            } => {
                self.reversals.push(entry(proof, *reversal_cents));
            }
            _ => unreachable!("non-order event"),
        }
    }

    // A merchant link and a network conversion are independent supporting
    // records. Agreeing evidence must not erase an answered inquiry or count
    // twice. Disagreement on source, click time or explicit lead is a hold.
    fn merge_source(&mut self, at: i64, source: &'a Id, lead: Option<&'a Id>) -> bool {
        if self.link.is_some_and(|t| t != at)
            || self.source.is_some_and(|s| s != source)
            || self.lead.zip(lead).is_some_and(|(a, b)| a != b)
        {
            return true;
        }
        self.source = Some(source);
        self.link = Some(at);
        self.lead = self.lead.or(lead);
        false
    }

    fn earned(&self, at: i64) -> i64 {
        let refunds: i64 = self
            .refunds
            .iter()
            .filter(|e| e.at <= at)
            .map(|e| e.cents)
            .sum();
        (self.amount - refunds) * self.rate / 10000
    }

    fn settle(
        &self,
        paid: i64,
        share: Option<Share<'a>>,
    ) -> Result<(&'static str, Money), &'static str> {
        let mut m = Money {
            refunded_cents: self.refunds.iter().map(|r| r.cents).sum(),
            ..Money::default()
        };
        if m.refunded_cents > self.amount || self.refunds.iter().any(|r| r.at < paid) {
            return Err("核实退款金额和时间");
        }
        m.estimated_cents = self.earned(i64::MAX);
        let mut status = "estimated";
        if let Some(review) = single(&self.reviews) {
            if review.at < paid || review.cents > self.earned(review.at) {
                return Err("审核额或时间不符");
            }
            m.approved_cents = review.cents;
            status = "approved";
        }
        if let Some(out) = single(&self.payouts) {
            let review = single(&self.reviews).ok_or("待审核单")?;
            if out.at < review.at || out.cents != review.cents.min(self.earned(out.at)) {
                return Err("拨款与审核单不符");
            }
            m.disbursed_cents = out.cents;
            status = "disbursed";
        }
        // A shared bank credit is a single batch document. Keep the gross
        // commission for refund liability and deduct the transfer fee once.
        let bank = match (single(&self.receipts), share) {
            (Some(_), Some(_)) => return Err("同一订单有两种入账凭证"),
            (Some(single), None) => Some((single.at, single.cents)),
            (None, Some(part)) => {
                m.fee_cents = part.fee;
                Some((part.at, part.line.earnings_cents))
            }
            (None, None) => None,
        };
        let mut gross = 0;
        if let Some((at, cents)) = bank {
            let out = single(&self.payouts).ok_or("待拨款凭证")?;
            if at < out.at || cents != out.cents {
                return Err("入账与拨款不符");
            }
            gross = cents;
            m.received_cents = gross - m.fee_cents;
            m.cost_cents = share.map_or(self.cost, |s| s.line.cost_cents);
            m.tax_cents = share.map_or(self.tax, |s| s.line.tax_cents);
            status = "received";
        }
        // Both lists are ordered by event time, including late deliveries.
        let mut refunds = self.refunds.iter().peekable();
        let mut remaining = self.amount;
        for reversal in &self.reversals {
            while let Some(r) = refunds.next_if(|r| r.at <= reversal.at) {
                remaining -= r.cents;
            }
            let (bank_at, _) = bank.ok_or("待入账凭证")?;
            m.reversed_cents += reversal.cents;
            if reversal.at < bank_at || m.reversed_cents > gross - remaining * self.rate / 10000 {
                return Err("待核对退款与扣回凭证");
            }
            status = "reversed";
        }
        m.net_cents = m.received_cents - m.reversed_cents - m.cost_cents - m.tax_cents;
        m.outstanding_cents = (gross - m.reversed_cents - m.estimated_cents).max(0);
        if m.outstanding_cents > 0 {
            status = "clawback_due"
        } else if m.refunded_cents == self.amount && bank.is_none() {
            status = "refunded"
        }
        Ok((status, m))
    }

    fn matched(
        &self,
        windows: &Windows,
        contacts: &Contacts,
    ) -> Result<(&'a Id, i64), &'static str> {
        if self.checkout_conflict {
            return Err("订单、来源或支付凭证冲突");
        }
        let placed = self.placed.ok_or("待厂商订单")?;
        let source = self.source.ok_or("待来源凭证")?;
        let linked = self.link.ok_or("待来源时间")?;
        if !in_window(windows, source, linked)
            || !in_window(windows, source, placed)
            || linked > placed
        {
            return Err("发布回执缺失或来源已失效");
        }
        if let Some(key) = self.lead {
            let l = contacts.leads.get(key).ok_or("待匿名咨询")?;
            if &l.source != source
                || !in_window(windows, source, l.at)
                || !l.qualified
                || !l.answered_at.is_some_and(|t| t <= placed)
            {
                return Err("请核对来源、咨询及答复时间");
            }
        }
        Ok((source, placed))
    }

    // The order, attribution, optional answered inquiry and payment must
    // agree even to put a customer reminder on hold. No revenue is projected.
    pub(super) fn pending_payment(
        &self,
        order: &'a Id,
        candidates: &Windows,
        contacts: &Contacts,
    ) -> Option<(&'a Id, super::receipt_reviews::Payment<'a>)> {
        let (source, placed) = self.matched(candidates, contacts).ok()?;
        let paid_at = self.paid?;
        if paid_at < placed || self.amount != self.paid_amount {
            return None;
        }
        Some((
            source,
            super::receipt_reviews::Payment {
                order,
                payment: self.payment?,
                paid_at,
                lead: self.lead,
            },
        ))
    }

    fn evaluate(&self, share: Option<Share<'a>>) -> Result<(&'static str, Money), &'static str> {
        // Checkout and support are already reconciled independently. Hold
        // every cent, including when this order belongs to a shared credit.
        if self.settlement_conflict {
            return Err("结算凭证冲突，请内部核账");
        }
        if let Some(action) = self.action {
            if action.state == ActionState::Reversed {
                return Err("联盟转化已撤销，请核对退款与扣回");
            }
            if action.amount != self.amount {
                return Err("联盟转化与订单金额不符");
            }
        }
        let has_settlement = !self.reviews.is_empty()
            || !self.payouts.is_empty()
            || self.has_receipt()
            || !self.reversals.is_empty();
        let Some(paid) = self.paid else {
            if has_settlement || !self.refunds.is_empty() {
                return Err("账证已到，待核实订单支付");
            }
            return Ok(("placed", Money::default()));
        };
        if !self.eligible {
            if has_settlement {
                return Err("不计佣订单存在结算记录");
            }
            return Ok(("excluded", Money::default()));
        }
        if self
            .action
            .is_some_and(|a| a.payout != self.amount * self.rate / 10000)
        {
            return Err("联盟转化与模拟计佣规则不符");
        }
        self.settle(paid, share)
    }

    pub(super) fn has_receipt(&self) -> bool {
        !self.receipts.is_empty()
    }

    // Dry-run the same settlement used by the final order projection.
    // A bad member must prevent allocation to every member of the batch.
    pub(super) fn check_line(
        &self,
        line: &Line,
        withdrawn_at: i64,
        share: Option<Share<'a>>,
        windows: &Windows,
        contacts: &Contacts,
    ) -> Result<(), &'static str> {
        let (source, placed) = self.matched(windows, contacts)?;
        let action = self.action.ok_or("待联盟转化凭证")?;
        if self.has_receipt()
            || !self.paid.is_some_and(|paid| paid >= placed)
            || self.paid_amount != self.amount
            || !self.eligible
            || action.state != ActionState::Approved
            || action.id != line.action
            || action.oid != line.order
            || source != &line.source
            || self.amount != line.sale_cents
            || action.campaign_id != line.campaign_id
            || action.action_tracker_id != line.action_tracker_id
        {
            return Err("转化、订单或来源不符");
        }
        let payout = single(&self.payouts).ok_or("待逐单拨款凭证")?;
        if payout.at > withdrawn_at
            || payout.cents != line.earnings_cents
            || payout.cents > self.earned(withdrawn_at)
        {
            return Err("提现与逐单拨款不符");
        }
        self.evaluate(share)?;
        Ok(())
    }

    pub(super) fn row(
        &self,
        id: &Id,
        windows: &Windows,
        contacts: &mut Contacts,
        sources: &mut Sources,
    ) -> Value {
        let review = single(&self.reviews);
        let payout = single(&self.payouts);
        let receipt = single(&self.receipts);
        let mut value = json!({"order":id,"source":self.source,"lead":self.lead,"amount_cents":self.amount,
            "action_state":self.action.map(|a| &a.state),"action_id":self.action.map(|a| &a.id),
            "payment":self.payment,"proof":self.proof.or_else(|| self.action.map(|a| &a.id)),"statement":review.map(|e|e.id),
            "payout":payout.map(|e|e.id),"receipt":receipt.map(|e|e.id),
            "refunds":self.refunds,"reversals":self.reversals,
            "placed_at":self.placed,"paid_at":self.paid,"attributed_at":self.link,
            "reviewed_at":review.map(|e|e.at),"disbursed_at":payout.map(|e|e.at),
            "withdrawal":self.share.map(|s|s.batch),
            "received_at":receipt.map(|e|e.at).or_else(||self.share.map(|s|s.at))});
        let mut path = PurchasePath::Pending;
        let mut payment_confirmed = false;
        let result = (|| {
            let (source, placed) = self.matched(windows, contacts)?;
            // A voided conversion or a commission dispute does not make a
            // confirmed buyer an unanswered prospect again.
            if let Some(paid) = self.paid {
                if paid < placed || self.amount != self.paid_amount {
                    return Err("核对支付时间和金额");
                }
                payment_confirmed = true;
                if let Some(l) = self.lead.and_then(|key| contacts.leads.get_mut(key)) {
                    l.decision_at = Some(l.decision_at.map_or(paid, |old| old.min(paid)));
                }
            }
            // The read-only partner snapshot can identify the article
            // without carrying any inquiry information. Only the complete
            // mock checkout attribution can attest to a direct purchase.
            path = match (self.lead, self.proof) {
                (Some(_), _) => PurchasePath::Assisted,
                (None, Some(_)) => PurchasePath::Direct,
                (None, None) => PurchasePath::Pending,
            };
            let result = self.evaluate(self.share)?;
            if !matches!(result.0, "placed" | "excluded") {
                sources
                    .entry(source.clone())
                    .or_default()
                    .add(id, &result.1, path);
            }
            Ok(result)
        })();
        let (status, reason, m) = match result {
            Ok((status, m)) => (status, "", m),
            Err(reason) => ("unverified", reason, Money::default()),
        };
        // Multiple receipts may represent the same transfer. Surface their
        // common face value once, never sum them or guess between amounts.
        let disputed = self.receipts.first().filter(|first| {
            status == "unverified" && self.receipts.iter().all(|r| r.cents == first.cents)
        });
        value["unallocated_cents"] = json!(disputed.map_or(0, |e| e.cents));
        if self.settlement_conflict {
            value["settlement_review"] = json!({
                "payment_confirmed":payment_confirmed,
                "reviews":self.reviews, "payouts":self.payouts, "receipts":self.receipts,
            });
        }
        value["path"] = json!(path);
        value["status"] = json!(status);
        value["reason"] = json!(reason);
        if let (Some(row), Value::Object(fields)) = (value.as_object_mut(), json!(m)) {
            row.extend(fields);
        }
        value
    }
}
