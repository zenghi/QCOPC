//! Loopback-only, read-only Action pages. A vendor delivery pins the exact
//! bytes of every page. A partially read statement never changes attribution.
use super::{
    partner::Action, require, Engine, Event, Fact, Id, Stream, Validation, MAX_RECORDS,
    WRITE_FAILED,
};
use crate::{connectors::read_body, domain::now};
use ring::digest::{digest, SHA256};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{collections::BTreeMap, time::Duration};
use time::{
    format_description::well_known::{Rfc2822, Rfc3339},
    OffsetDateTime,
};

fn checksum(data: &[u8]) -> String {
    digest(&SHA256, data)
        .as_ref()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

// The manifest is part of the authenticated simulation protocol, not an
// Impact API field. Only the simulated vendor can announce or replace one.
#[derive(Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Manifest {
    id: Id,
    page_size: usize,
    total: usize,
    sha256: Vec<String>,
    replaces: Option<Id>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Feed {
    known: BTreeMap<Id, String>,
    completed: Option<Id>,
    pending: Option<Pending>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    manifest: Manifest,
    target: String,
    as_of: i64,
    staged: Vec<Event>,
    failures: u8,
    retry_at: i64,
}

impl Pending {
    fn page(&self) -> usize {
        self.staged.len() / self.manifest.page_size.max(1) + 1
    }
}

impl Feed {
    pub fn count(&self) -> usize {
        self.known.len()
    }

    pub fn queue(&mut self, m: Manifest, as_of: i64, target: &str) -> Validation<()> {
        require(
            (1..=100).contains(&m.page_size)
                && (1..=MAX_RECORDS).contains(&m.total)
                && m.sha256.len() == m.total.div_ceil(m.page_size)
                && m.sha256.len() <= 100
                && m.sha256.iter().all(|h| {
                    h.len() == 64
                        && h.bytes()
                            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                }),
            "请核对模拟账单页数、行数和校验值",
        )?;
        let fingerprint = checksum(&serde_json::to_vec(&m).map_err(|_| WRITE_FAILED)?);
        if let Some(saved) = self.known.get(&m.id) {
            return require(saved == &fingerprint, "同一批次不能更换内容");
        }
        require(self.known.len() < MAX_RECORDS, "模拟账单批次过多")?;
        require(
            self.pending.as_ref().map(|p| &p.manifest.id) == m.replaces.as_ref(),
            "请等当前批次完成或指定要替换的未完成批次",
        )?;
        self.known.insert(m.id.clone(), fingerprint);
        self.pending = Some(Pending {
            manifest: m,
            target: target.to_owned(),
            as_of,
            staged: vec![],
            failures: 0,
            retry_at: 0,
        });
        Ok(())
    }

    pub fn status(&self) -> Value {
        let pending = self.pending.as_ref().map(|p| {
            json!({
                "id":p.manifest.id, "next_page":p.page(), "pages":p.manifest.sha256.len(),
                "staged":p.staged.len(), "retry_at":p.retry_at,
            })
        });
        json!({"completed":self.completed,"pending":pending})
    }
}

// Only the fields needed to validate the range and match a conversion are
// deserialized. Pagination links, buyer attributes and snapshot deltas are
// never copied into the ledger or used to build a request.
#[derive(Deserialize)]
struct Page {
    #[serde(rename = "@page")]
    page: String,
    #[serde(rename = "@numpages")]
    pages: String,
    #[serde(rename = "@pagesize")]
    size: String,
    #[serde(rename = "@total")]
    total: String,
    #[serde(rename = "@start")]
    start: String,
    #[serde(rename = "@end")]
    end: String,
    #[serde(rename = "Actions")]
    rows: Vec<PageRow>,
}

// Decode directly from JSON so duplicate known fields cannot overwrite one
// another before validation. Ignore unrelated columns only at this boundary.
#[derive(Deserialize)]
struct PageRow {
    #[serde(rename = "ReferringDate")]
    date: String,
    #[serde(flatten)]
    action: Action,
}

struct Request {
    manifest: Manifest,
    page: usize,
    retry_at: i64,
    as_of: i64,
    same_target: bool,
}

impl Request {
    fn decode(&self, raw: &[u8], engine: &Engine) -> Option<Vec<Event>> {
        let m = &self.manifest;
        if m.sha256.get(self.page - 1)? != &checksum(raw) {
            return None;
        }
        let p: Page = serde_json::from_slice(raw).ok()?;
        let start = (self.page - 1).checked_mul(m.page_size)?;
        let stop = start.checked_add(m.page_size)?.min(m.total);
        if stop <= start {
            return None;
        }
        if p.page != self.page.to_string()
            || p.pages != m.sha256.len().to_string()
            || p.size != m.page_size.to_string()
            || p.total != m.total.to_string()
            || p.start != start.to_string()
            // The reference describes an inclusive end, but the example
            // uses an exclusive bound. The manifest and row count decide.
            || (p.end != (stop - 1).to_string() && p.end != stop.to_string())
            || p.rows.len() != stop.checked_sub(start)?
        {
            return None;
        }
        p.rows
            .into_iter()
            .map(|row| {
                let at = OffsetDateTime::parse(&row.date, &Rfc3339)
                    .ok()?
                    .unix_timestamp();
                let action = row.action;
                let e = Event {
                    at,
                    fact: Fact::Partner { action, lead: None },
                };
                e.validate(self.as_of).ok()?;
                (!engine.bridges.sensitive(&json!(&e))).then_some(e)
            })
            .collect()
    }

    // Errors return the minimum delay before retrying the exact same page.
    async fn fetch(&self, engine: &Engine) -> Result<Vec<Event>, i64> {
        if !self.same_target {
            return Err(60);
        }
        let response = engine
            .bridges
            .simulation_actions()
            .ok_or(60)?
            .query(&[("Page", self.page), ("PageSize", self.manifest.page_size)])
            .header("X-QCOPC-Snapshot", &self.manifest.id.0)
            .send()
            .await
            .map_err(|_| 1)?;
        if response.status() != reqwest::StatusCode::OK {
            let delay = response
                .headers()
                .get("Retry-After")
                .and_then(|value| {
                    let s = value.to_str().ok()?;
                    s.parse::<i64>().ok().or_else(|| {
                        OffsetDateTime::parse(s, &Rfc2822)
                            .ok()
                            .map(|d| d.unix_timestamp() - now())
                    })
                })
                .unwrap_or(1);
            // Retry-After is measured from receipt, not the start of the
            // current (truncated) wall-clock second.
            return Err(delay.max(1).saturating_add(1));
        }
        let raw = read_body(response).await.ok_or(1)?;
        self.decode(&raw, engine).ok_or(1)
    }
}

impl Engine {
    fn next_page(&self) -> Validation<Option<Request>> {
        self.store.vendor_demo(|_, saved| {
            let s = Stream::load(saved)?;
            Ok((
                s.statements.pending.map(|p| Request {
                    page: p.page(),
                    retry_at: p.retry_at,
                    as_of: p.as_of,
                    same_target: p.target == self.target,
                    manifest: p.manifest,
                }),
                None,
            ))
        })
    }

    fn record_page(&self, request: &Request, rows: Result<Vec<Event>, i64>) -> Validation<()> {
        self.store.vendor_demo(|ledger, saved| {
            // Re-read after the GET. A concurrent vendor delivery may have
            // added payment evidence or replaced the in-flight snapshot.
            let mut s = Stream::load(saved)?;
            let Some(p) = s.statements.pending.as_mut() else {
                return Ok(((), None));
            };
            if p.manifest.id != request.manifest.id || p.page() != request.page {
                return Ok(((), None));
            }
            match rows {
                Err(delay) => {
                    p.retry_at = now().saturating_add(delay.max(1 << p.failures.min(6)));
                    p.failures = p.failures.saturating_add(1);
                }
                Ok(rows) => {
                    p.retry_at = 0;
                    p.failures = 0;
                    p.staged.extend(rows);
                    if p.staged.len() == p.manifest.total {
                        let finished = s.statements.pending.take().unwrap();
                        s.as_of = s.as_of.max(finished.as_of);
                        s.events.extend(finished.staged);
                        require(s.events.len() <= MAX_RECORDS * 16, "模拟事件过多")?;
                        s.project(ledger)?;
                        s.statements.completed = Some(finished.manifest.id);
                    }
                }
            }
            Ok((
                (),
                Some(serde_json::to_string(&s).map_err(|_| WRITE_FAILED)?),
            ))
        })
    }

    pub async fn run_sim_statements(self) {
        if !self.referral_simulation || !self.bridges.is_local_rehearsal() {
            return;
        }
        loop {
            let delay = match self.next_page() {
                Ok(None) => {
                    self.statement_wake.notified().await;
                    continue;
                }
                Ok(Some(request)) => {
                    let remaining = request.retry_at.saturating_sub(now());
                    if remaining > 0 {
                        remaining.min(60) as u64
                    } else {
                        let rows = request.fetch(&self).await;
                        if self.record_page(&request, rows).is_ok() {
                            continue;
                        }
                        // A failed final projection cannot advance the cursor.
                        let _ = self.record_page(&request, Err(5));
                        5
                    }
                }
                Err(_) => 5,
            };
            tokio::select! {
                _ = self.statement_wake.notified() => (),
                _ = tokio::time::sleep(Duration::from_secs(delay)) => (),
            }
        }
    }
}
