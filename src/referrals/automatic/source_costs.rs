//! One independently documented production cost per simulated publication.
//! Missing evidence is not a zero expense. Never change settlement or cash.
use super::{require, settlement::Summary, Id, Sources, Validation, MAX_RECORDS};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(rename_all = "snake_case")]
enum Stage {
    Estimated,
    Incurred,
}

#[derive(Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
pub(super) struct Charge {
    source: Id,
    stage: Stage,
    proof: Id,
    pub amount_cents: i64,
}

// The document attests to the portion of this order's *existing* cost
// attributable to this exact charge. Explicit zero means unrelated.
#[derive(Serialize, Deserialize, Eq, PartialEq, Ord, PartialOrd)]
#[serde(deny_unknown_fields)]
pub(super) struct Allocation {
    source: Id,
    order: Id,
    cost_proof: Id,
    proof: Id,
    pub allocated_cents: i64,
}

#[derive(Default)]
struct Article<'a> {
    estimate: Option<&'a Charge>,
    incurred: Option<&'a Charge>,
    allocations: BTreeMap<&'a Id, &'a Allocation>,
    documents: BTreeSet<&'a Id>,
    conflict: bool,
}

impl Article<'_> {
    fn reconcile(&self, summary: &Summary) -> Result<(i64, i64), &'static str> {
        if self.conflict {
            return Err("制作费或分摊凭证冲突，请核对原始单据");
        }
        let cost = self.incurred.ok_or("待补实际制作费凭证")?;
        let mut allocated = 0;
        for (order, a) in &self.allocations {
            let limit = summary
                .order_costs
                .get(*order)
                .ok_or("待核对分摊订单、来源与到账费用")?;
            if cost.proof != a.cost_proof || a.allocated_cents > *limit {
                return Err("分摊与制作费凭证或按单成本不符");
            }
            allocated += a.allocated_cents;
        }
        // The checks above proved the submitted orders are a subset.
        if self.allocations.len() != summary.order_costs.len() {
            return Err("待补按单成本归属凭证");
        }
        if allocated > cost.amount_cents {
            return Err("已分摊金额超过实际制作费");
        }
        Ok((allocated, cost.amount_cents - allocated))
    }

    fn report(&self, summary: &Summary) -> (Value, Option<i64>) {
        let result = self.reconcile(summary);
        let net = result.ok().map(|(_, extra)| summary.net() - extra);
        let cost = self.incurred.filter(|_| !self.conflict);
        let estimate = self.estimate.filter(|_| !self.conflict);
        let missing: Vec<_> = summary
            .order_costs
            .keys()
            .filter(|order| !self.allocations.contains_key(*order))
            .collect();
        // If claims disagree, list the documents for review without
        // presenting an arbitrary version as the allocation.
        let allocations: Vec<_> = self
            .allocations
            .values()
            .filter(|_| !self.conflict)
            .collect();
        let disputed: Vec<_> = self.documents.iter().filter(|_| self.conflict).collect();
        let detail = json!({
            "status": if result.is_ok() { "verified" } else { "pending" },
            "reason": result.err().unwrap_or_default(),
            "cash_cents": summary.cash(),
            "estimate_cents": estimate.map(|c| c.amount_cents),
            "estimate_proof": estimate.map(|c| &c.proof),
            "incurred_cents": cost.map(|c| c.amount_cents),
            "proof": cost.map(|c| &c.proof),
            "allocations": allocations,
            "missing_orders": missing,
            "conflict_proofs": disputed,
            "allocated_cents": result.ok().map(|(applied, _)| applied),
            "extra_cents": result.ok().map(|(_, extra)| extra),
            "net_cents": net,
        });
        (detail, net)
    }
}

#[derive(Default)]
pub(super) struct Book<'a> {
    articles: BTreeMap<&'a Id, Article<'a>>,
    proofs: BTreeMap<&'a Id, &'a Id>,
    orders: BTreeMap<&'a Id, &'a Id>,
    held: BTreeSet<&'a Id>,
}

impl<'a> Book<'a> {
    // Exact replays are already collapsed by the event stream. Never pick
    // the first (or last) of conflicting documents, even across articles.
    fn claim(&mut self, source: &'a Id, proof: &'a Id) -> &mut Article<'a> {
        if let Some(other) = self.proofs.insert(proof, source) {
            self.held.extend([source, other]);
        }
        let article = self.articles.entry(source).or_default();
        article.documents.insert(proof);
        article
    }

    pub fn charge(&mut self, c: &'a Charge) {
        let article = self.claim(&c.source, &c.proof);
        let slot = match c.stage {
            Stage::Estimated => &mut article.estimate,
            Stage::Incurred => &mut article.incurred,
        };
        article.conflict |= slot.replace(c).is_some();
    }

    pub fn allocation(&mut self, a: &'a Allocation) {
        if let Some(other) = self.orders.insert(&a.order, &a.source) {
            self.held.extend([&a.source, other]);
        }
        let article = self.claim(&a.source, &a.proof);
        article.allocations.insert(&a.order, a);
    }

    pub fn check_proofs(&mut self, reserved: impl Fn(&Id) -> bool) -> Validation<()> {
        require(
            self.articles.len() <= MAX_RECORDS && self.orders.len() <= MAX_RECORDS,
            "模拟制作费记录已达上限",
        )?;
        for (proof, source) in &self.proofs {
            if reserved(proof) {
                self.held.insert(source);
            }
        }
        Ok(())
    }

    pub fn report(mut self, sources: Sources) -> (Vec<Value>, Value) {
        let mut cash = 0;
        let mut total = 0;
        let mut pending = 0;
        let mut rows = Vec::with_capacity(sources.len());
        for (source, summary) in sources {
            let mut article = self.articles.remove(&source).unwrap_or_default();
            article.conflict |= self.held.contains(&source);
            let (cost, net) = article.report(&summary);
            cash += summary.cash();
            if let Some(amount) = net {
                total += amount;
            } else {
                pending += 1;
            }
            let mut row = json!(summary);
            row["source"] = json!(source);
            row["source_cost"] = cost;
            rows.push(row);
        }
        // A cost may precede a delayed publication receipt. It cannot
        // create a source or be silently dropped from an aggregate.
        pending += self.articles.len();
        let totals = json!({
            "cash_cents": cash,
            "net_cents": (pending == 0 && !rows.is_empty()).then_some(total),
            "pending": pending,
            "unmatched": self.articles.keys().collect::<Vec<_>>(),
        });
        (rows, totals)
    }
}
