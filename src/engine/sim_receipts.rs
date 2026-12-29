//! Resolve lost acknowledgements from an isolated local publication journal.
//! No draft, credential, or write request ever leaves this reader.
use super::{Engine, Job, Ledger, SimReceiptCheck, Status, Validation};
use crate::{connectors::read_body, content::SIM_BLOG, domain::now};
use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

const LIMIT: u8 = 3;

#[derive(PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum CheckState {
    Pending,
    Paused,
    Expired,
    TargetChanged,
    Stopped,
}

pub(super) fn prepare(payload: &Value, expires: i64) -> SimReceiptCheck {
    // The simulator hashes the same compact, sorted UTF-8 JSON, including the
    // original job, checkout path, disclosure and every field of the draft.
    let sha256 = digest(&SHA256, payload.to_string().as_bytes())
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    SimReceiptCheck {
        sha256,
        sent_at: now(),
        expires,
        attempts: 0,
        retry_at: 0,
    }
}

pub(super) fn interrupted(job: &mut Job) {
    job.transition(
        Status::Unknown,
        "模拟发布响应中断，仅只读核对原回执，不再发送",
    );
    if let Some(check) = job.sim_check.as_mut() {
        check.retry_at = job.updated_at + 2;
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Receipt {
    published: bool,
    receipt_id: String,
    job_id: String,
    payload_sha256: String,
    published_at: i64,
}

fn verify(job: &str, check: &SimReceiptCheck, body: &[u8]) -> Option<Receipt> {
    let r: Receipt = serde_json::from_slice(body).ok()?;
    (r.published
        && r.job_id == job
        && r.receipt_id == format!("sim-{job}")
        && r.payload_sha256 == check.sha256
        && (check.sent_at..check.expires).contains(&r.published_at)
        && r.published_at <= now())
    .then_some(r)
}

pub(super) fn acknowledgement(
    job: &Job,
    check: &SimReceiptCheck,
    body: &[u8],
) -> Option<(String, Option<i64>)> {
    let receipt = verify(&job.id, check, body)?;
    (receipt.published_at >= job.due_at).then_some((receipt.receipt_id, Some(receipt.published_at)))
}

enum Outcome {
    Found(Receipt),
    Retry,
    Invalid,
}

struct Lookup {
    job: String,
    check: SimReceiptCheck,
}

impl Lookup {
    async fn fetch(&self, engine: &Engine) -> Outcome {
        let Some(get) = engine.bridges.simulation_receipt(&self.job) else {
            return Outcome::Invalid;
        };
        let Ok(response) = get.send().await else {
            return Outcome::Retry;
        };
        match response.status().as_u16() {
            200 => {}
            404 | 408 | 429 | 500..=599 => return Outcome::Retry,
            _ => return Outcome::Invalid,
        }
        let Some(body) = read_body(response).await else {
            return Outcome::Invalid;
        };
        match verify(&self.job, &self.check, &body) {
            Some(r) => Outcome::Found(r),
            None => Outcome::Invalid,
        }
    }
}

impl Engine {
    // The same decision governs the owner view, the GET and its commit.
    fn receipt_state(&self, ledger: &Ledger, job: &Job, t: i64) -> CheckState {
        use CheckState::*;
        if !self.referral_simulation || job.status != Status::Unknown || !job.receipt.is_empty() {
            return Stopped;
        }
        let Some(goal) = ledger.goals.iter().find(|g| g.id == job.goal_id) else {
            return Stopped;
        };
        if goal.plan.publish_target != self.target || self.target.is_empty() {
            return TargetChanged;
        }
        if job.platform != SIM_BLOG
            || !self.allowed.iter().any(|s| s == SIM_BLOG)
            || goal.plan.publish_until.is_none()
            || goal.plan.publish_platforms.is_none()
            || !goal.plan.publishes_to(SIM_BLOG)
        {
            return Stopped;
        }
        if goal.expired_at(t) {
            return Expired;
        }
        if ledger.paused || goal.paused {
            return Paused;
        }
        Pending
    }

    pub(super) fn receipt_progress(&self, ledger: &Ledger, job: &Job, t: i64) -> Option<Value> {
        let check = job.sim_check.as_ref()?;
        if !self.referral_simulation || job.status != Status::Unknown {
            return None;
        }
        let status = if check.attempts >= LIMIT && t >= check.retry_at {
            CheckState::Stopped
        } else {
            self.receipt_state(ledger, job, t)
        };
        Some(json!({"attempts":check.attempts, "limit":LIMIT,
            "retry_at":check.retry_at, "status":status}))
    }

    // Consume a bounded attempt durably before I/O. Restart cannot multiply
    // the budget. One reader services the earliest due job without holding
    // SQLite across a network request.
    fn claim_receipt(&self) -> Validation<Option<Lookup>> {
        let t = now();
        let candidate = self.store.read(|l| {
            l.jobs
                .iter()
                .filter_map(|j| {
                    let check = j.sim_check.as_ref()?;
                    (check.attempts < LIMIT
                        && check.retry_at <= t
                        && self.receipt_state(l, j, t) == CheckState::Pending)
                        .then_some((check.retry_at, &j.id))
                })
                .min()
                .map(|(_, id)| id.clone())
        });
        let Some(id) = candidate else { return Ok(None) };
        self.store.change(|l| {
            let Some(i) = l
                .jobs
                .iter()
                .position(|j| j.id == id && self.receipt_state(l, j, now()) == CheckState::Pending)
            else {
                return Ok(None);
            };
            let Some(check) = l.jobs[i].sim_check.as_mut() else {
                return Ok(None);
            };
            if check.attempts >= LIMIT || check.retry_at > t {
                return Ok(None);
            }
            check.attempts += 1;
            check.retry_at = t + (2 << check.attempts);
            Ok(Some(Lookup {
                job: id,
                check: check.clone(),
            }))
        })
    }

    fn finish_receipt(&self, query: Lookup, outcome: Outcome) -> Validation<()> {
        self.store.change(|l| {
            let Some(i) = l.jobs.iter().position(|j| {
                j.id == query.job
                    && j.sim_check.as_ref() == Some(&query.check)
                    && self.receipt_state(l, j, now()) == CheckState::Pending
            }) else {
                return Ok(());
            };
            let receipt = match outcome {
                Outcome::Found(r)
                    if r.published_at <= l.jobs[i].updated_at
                        && r.published_at >= l.jobs[i].due_at
                        && !l.jobs.iter().any(|j| j.receipt == r.receipt_id) =>
                {
                    Some(r)
                }
                Outcome::Retry if query.check.attempts < LIMIT => return Ok(()),
                _ => None,
            };
            let job = &mut l.jobs[i];
            job.sim_check = None;
            let level = if let Some(r) = receipt {
                job.receipt = r.receipt_id;
                job.sim_published_at = Some(r.published_at);
                job.transition(Status::Published, "已只读核实模拟发布回执，未重新发布");
                "ok"
            } else {
                job.transition(
                    Status::Unknown,
                    "模拟发布回执未能核实，已停止查询，禁止重发",
                );
                "warn"
            };
            let (goal, detail) = (job.goal_id.clone(), job.detail.clone());
            l.log(&goal, detail, level);
            Ok(())
        })
    }

    pub async fn run_sim_receipts(self) {
        if !self.referral_simulation || !self.bridges.is_local_rehearsal() {
            return;
        }
        loop {
            match self.claim_receipt() {
                Ok(Some(query)) => {
                    let outcome = query.fetch(&self).await;
                    if self.finish_receipt(query, outcome).is_err() {
                        eprintln!("模拟回执核对未能保存");
                    }
                }
                Err(_) => eprintln!("模拟回执核对未能登记，未查询"),
                Ok(None) => (),
            }
            tokio::time::sleep(Duration::from_millis(350)).await;
        }
    }
}
