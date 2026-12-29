//! Internal work while an original mock publication is still unverified.
//! Derived from one snapshot. No additional claim, write or network request.
use super::{Contacts, Deadlines, Engine, Id, Ledger, Statement, Windows};
use crate::{
    content::SIM_BLOG,
    domain::{now, Job, Status},
    engine::sim_receipts::{CheckState, Phase, Progress},
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

#[derive(Serialize)]
pub(super) struct Payment<'a> {
    pub order: &'a Id,
    pub payment: &'a Id,
    #[serde(skip)]
    pub paid_at: i64,
    pub lead: Option<&'a Id>,
}

#[derive(Serialize)]
pub(super) struct Review<'a> {
    id: String,
    source: &'a Id,
    job_id: &'a str,
    owner: &'static str,
    status: &'static str,
    label: &'static str,
    next_step: &'static str,
    review_at: i64,
    attempts: u8,
    limit: u8,
    pub orders: Vec<Payment<'a>>,
}

fn review<'a>(
    job: &'a Job,
    source: &'a Id,
    p: Progress,
    end: i64,
    orders: Vec<Payment<'a>>,
) -> Review<'a> {
    use CheckState::*;
    // The seller clock can advance independently of the publication host.
    // A manual task starts no earlier than its first supporting payment.
    let manual_at = orders
        .iter()
        .map(|o| o.paid_at)
        .min()
        .unwrap_or_default()
        .max(job.updated_at);
    let (status, label, next_step, review_at) = match (p.status, p.phase) {
        (_, Phase::Conflict) => (
            "conflict",
            "回执证据冲突或查询被拒",
            "已停止查询。核对原稿、发布时间和授权，禁止重发。",
            manual_at,
        ),
        (_, Phase::Unavailable) => (
            "unavailable",
            "回执服务连续三次不可用",
            "已停止查询。人工核对原渠道记录和支付凭证，禁止重发。",
            manual_at,
        ),
        (Paused, _) => (
            "paused",
            "回执核对已暂停",
            "先核对暂停原因和剩余授权时间，暂停期间不查询。",
            manual_at,
        ),
        (TargetChanged, _) => (
            "target_changed",
            "发布目标已变更",
            "核对原渠道和授权，不向新目标查询。",
            manual_at,
        ),
        (Expired, _) => (
            "expired",
            "发布授权已截止",
            "仅核对留存记录，不再查询或重发。",
            end.max(manual_at),
        ),
        (Stopped, _) => (
            "stopped",
            "未获查询授权",
            "请核对原授权和渠道记录，不再查询或重发。",
            manual_at,
        ),
        (Pending, _) if p.retry_at >= end => (
            "no_retry",
            "授权期内不再发起新查询",
            "下次查询时间超出授权期限。请复查原渠道记录，不延长授权或重发。",
            manual_at,
        ),
        (Pending, Phase::Throttled) => (
            "throttled",
            "按服务要求等待",
            "到时自动只读核对原回执，无需催单或重发。",
            p.retry_at,
        ),
        (Pending, Phase::Lookup) => (
            "waiting",
            "正在核对原回执",
            "等待只读核对结果，无需催单或重发。",
            p.retry_at,
        ),
    };
    Review {
        id: format!("receipt-{}", job.id),
        source,
        job_id: &job.id,
        owner: "执行端",
        status,
        label,
        next_step,
        review_at,
        attempts: p.attempts,
        limit: p.limit,
        orders,
    }
}

pub(super) fn project<'a>(
    engine: &Engine,
    ledger: &'a Ledger,
    deadlines: &Deadlines,
    orders: &BTreeMap<&'a Id, Statement<'a>>,
    conflicts: &BTreeSet<&Id>,
    contacts: &Contacts,
) -> Vec<Review<'a>> {
    if orders.is_empty() || !engine.referral_simulation {
        return Vec::new();
    }
    // These bounds only exclude impossible matches. Never merge them with
    // verified publication windows, even when the payment is undisputed.
    let mut candidates = Windows::new();
    let mut jobs = BTreeMap::new();
    for job in &ledger.jobs {
        if job.status != Status::Unknown || job.platform != SIM_BLOG || !job.receipt.is_empty() {
            continue;
        }
        let Some(sent) = job
            .sim_check
            .as_ref()
            .map(|c| c.sent_at)
            .or(job.sim_sent_at)
        else {
            continue;
        };
        let Some(&end) = deadlines.get(job.goal_id.as_str()) else {
            continue;
        };
        let source = Id(format!("sim-{}", job.id));
        candidates.insert(source.clone(), (sent.max(job.due_at), end));
        jobs.insert(source, (job, end));
    }
    if candidates.is_empty() {
        return Vec::new();
    }
    let mut groups = BTreeMap::<_, Vec<_>>::new();
    for (order, statement) in orders {
        if !conflicts.contains(order) {
            if let Some((source, payment)) = statement.pending_payment(order, &candidates, contacts)
            {
                groups.entry(source).or_default().push(payment);
            }
        }
    }
    let t = now();
    let mut reviews: Vec<_> = groups
        .into_iter()
        .filter_map(|(source, orders)| {
            let &(job, end) = jobs.get(source)?;
            let progress = engine.receipt_progress(ledger, job, t)?;
            Some(review(job, source, progress, end, orders))
        })
        .collect();
    reviews.sort_by_key(|r| r.review_at);
    reviews
}
