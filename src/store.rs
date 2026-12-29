//! One writer, one durable ledger. Only publish an in-memory change after SQLite
//! acknowledges it. A process crash can never roll back the intent to publish
//! after a request was sent. All external I/O is outside the transaction.
use crate::{
    assignments::Stage,
    domain::{Kind, Ledger, Validation},
};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};
use std::{
    fs::{File, OpenOptions},
    path::Path,
    sync::Mutex,
};

// The gateway caps a rendered snapshot at 32 MiB. Admission is deliberately
// stricter: ERP projections, workers and pending results can expand the view.
const ADMISSION_LIMIT: usize = 16 * 1024 * 1024;
pub(crate) const WRITE_FAILED: &str = "写入失败，本次变更未生效";
const FULL: &str =
    "工作台容量不足，本次新增未保存。请联系管理员备份并归档历史数据。已有任务仍可收尾或紧急暂停。";

// Older hosts silently ignore unknown fields on a flattened goal, and
// would interpret auto_publish as approval of ALL its channels. Enclose
// the ledger on the first explicit channel grant so those hosts refuse
// to open it. Legacy ledgers keep their original representation.
#[derive(serde::Serialize, serde::Deserialize)]
enum Snapshot<T> {
    #[serde(rename = "qcopc.v2")]
    V2(T),
    // V2 readers ignore new flattened plan fields, including deadlines.
    #[serde(rename = "qcopc.v3")]
    V3(T),
}

fn encode(ledger: &Ledger) -> serde_json::Result<String> {
    if ledger.goals.iter().any(|g| g.plan.publish_until.is_some()) {
        return serde_json::to_string(&Snapshot::V3(ledger));
    }
    if ledger
        .goals
        .iter()
        .any(|g| g.plan.publish_platforms.is_some())
    {
        serde_json::to_string(&Snapshot::V2(ledger))
    } else {
        serde_json::to_string(ledger)
    }
}

fn decode(text: &str) -> serde_json::Result<Ledger> {
    match serde_json::from_str::<Snapshot<Ledger>>(text) {
        Ok(Snapshot::V2(ledger) | Snapshot::V3(ledger)) => Ok(ledger),
        Err(_) => serde_json::from_str(text),
    }
}

fn at_capacity(next: &Ledger, bytes: usize, limit: usize) -> bool {
    if bytes > limit {
        return true;
    }
    // Reserve output space even for paused queues. Allow up to 24 MiB with
    // estimated results included. These are estimates, never completion caps.
    let delegations = next
        .assignments
        .iter()
        .filter(|a| a.stage != Stage::Done)
        .count();
    let drafts = next
        .jobs
        .iter()
        .filter(|j| j.kind == Kind::Content && j.draft.is_none())
        .count();
    bytes
        .saturating_add(delegations.saturating_mul(72 * 1024))
        .saturating_add(drafts.saturating_mul(64 * 1024))
        > limit + limit / 2
}

pub struct Store {
    inner: Mutex<(Connection, Ledger)>,
    _file_lock: Option<File>,
}
impl Store {
    pub fn open(path: &Path) -> Result<Self> {
        let lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .write(true)
            .open(path.with_extension("lock"))?;
        lock.try_lock()
            .context("相同数据目录已在使用，不能同时启动两个调度服务")?;
        let conn = Connection::open(path)?;
        Self::new(conn, Some(lock))
    }
    pub fn memory() -> Result<Self> {
        Self::new(Connection::open_in_memory()?, None)
    }
    fn new(conn: Connection, lock: Option<File>) -> Result<Self> {
        conn.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS ledger(id INTEGER PRIMARY KEY CHECK (id=1), state TEXT NOT NULL);
            CREATE TABLE IF NOT EXISTS referral_demo(id INTEGER PRIMARY KEY CHECK (id=1), journal TEXT NOT NULL);")?;
        let text = conn
            .query_row("SELECT state FROM ledger WHERE id=1", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        let state = match text {
            None => Ledger::default(),
            Some(t) => decode(&t).context("数据库格式无效或版本不兼容，保留原文件并停止")?,
        };
        Ok(Self {
            inner: Mutex::new((conn, state)),
            _file_lock: lock,
        })
    }
    pub fn read<R>(&self, f: impl FnOnce(&Ledger) -> R) -> R {
        f(&self.inner.lock().expect("ledger lock poisoned").1)
    }
    // Simulation data never enters Ledger, its snapshots, real orders or worker
    // payloads. Serialize read/validate/write under the existing single writer.
    pub(crate) fn referral_demo<R>(
        &self,
        project: impl FnOnce(Option<&str>) -> Validation<(R, Option<String>)>,
    ) -> Validation<R> {
        let guard = self.inner.lock().expect("ledger lock poisoned");
        let saved: Option<String> = guard
            .0
            .query_row("SELECT journal FROM referral_demo WHERE id=1", [], |row| {
                row.get(0)
            })
            .optional()
            .map_err(|_| "模拟记录读取失败")?;
        let (result, changed) = project(saved.as_deref())?;
        if let Some(journal) = changed {
            guard
                .0
                .execute(
                    "INSERT INTO referral_demo VALUES(1, ?1)
                ON CONFLICT(id) DO UPDATE SET journal=excluded.journal",
                    [journal],
                )
                .map_err(|_| WRITE_FAILED)?;
        }
        Ok(result)
    }
    // Only called on the isolated simulator. Read publication receipts and
    // merge a whole vendor delivery under the same single-writer lock.
    pub(crate) fn vendor_demo<R>(
        &self,
        merge: impl FnOnce(&Ledger, Option<&str>) -> Validation<(R, Option<String>)>,
    ) -> Validation<R> {
        let guard = self.inner.lock().expect("ledger lock poisoned");
        let conn = &guard.0;
        conn.execute_batch(
            "CREATE TABLE IF NOT EXISTS vendor_demo(
            id INTEGER PRIMARY KEY CHECK(id=1), events TEXT NOT NULL);",
        )
        .map_err(|_| WRITE_FAILED)?;
        let saved: Option<String> = conn
            .query_row("SELECT events FROM vendor_demo WHERE id=1", [], |r| {
                r.get(0)
            })
            .optional()
            .map_err(|_| "模拟厂商记录读取失败")?;
        let (result, changes) = merge(&guard.1, saved.as_deref())?;
        if let Some(data) = changes {
            conn.execute("INSERT INTO vendor_demo VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET events=excluded.events",[data])
                .map_err(|_|WRITE_FAILED)?;
        }
        Ok(result)
    }
    pub fn change<R>(&self, f: impl FnOnce(&mut Ledger) -> Validation<R>) -> Validation<R> {
        self.change_with_limit(ADMISSION_LIMIT, f)
    }
    fn change_with_limit<R>(
        &self,
        limit: usize,
        f: impl FnOnce(&mut Ledger) -> Validation<R>,
    ) -> Validation<R> {
        let mut guard = self.inner.lock().expect("ledger lock poisoned");
        let mut next = guard.1.clone();
        let result = f(&mut next)?;
        let text = encode(&next).map_err(|_| "存储序列化失败")?;
        // Check the prospective state under the writer lock, after the command
        // has resolved idempotency and before persisting any side effects.
        if (next.goals.len() > guard.1.goals.len()
            || next.assignments.len() > guard.1.assignments.len()
            || next.erp.starts_new_business(&guard.1.erp))
            && at_capacity(&next, text.len(), limit)
        {
            return Err(FULL.into());
        }
        guard.0.execute("INSERT INTO ledger VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET state=excluded.state",[text])
        .map_err(|err|{eprintln!("SQLite write failed: {err}");WRITE_FAILED})?;
        guard.1 = next;
        Ok(result)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{assignments::Brief, domain::Plan};
    use serde_json::json;

    fn plan(key: &str) -> Plan {
        serde_json::from_value(json!({
            "request_id":key, "title":"推广", "product":"耳机",
            "price_cents":1000, "cost_cents":400, "margin_pct":20,
            "stock":20, "platforms":["微博"]
        }))
        .unwrap()
    }

    fn brief(key: &str) -> Brief {
        Brief {
            request_id: key.into(),
            title: "周报".into(),
            kind: "文档".into(),
            brief: "整理已给出的内容".into(),
        }
    }

    #[test]
    fn scoped_grants_require_a_host_that_understands_channel_consent() {
        let mut ledger = Ledger::default();
        let allowed = vec!["微博".into(), "X".into()];
        let mut old = plan("all");
        old.platforms.clone_from(&allowed);
        old.auto_publish = true;
        old.publish_target = "brand".into();
        ledger.create(old.clone(), "", &allowed, "brand").unwrap();
        let legacy = encode(&ledger).unwrap();
        assert_eq!(legacy, serde_json::to_string(&ledger).unwrap());
        let mut restored = decode(&legacy).unwrap();
        assert!(restored.goals[0].plan.publishes_to("X"));

        old.request_id = "subset".into();
        old.publish_platforms = Some(vec!["微博".into()]);
        restored.create(old, "", &allowed, "brand").unwrap();
        let scoped = encode(&restored).unwrap();
        // The previous reader expects the raw Ledger at the root.
        assert!(serde_json::from_str::<Ledger>(&scoped).is_err());
        let state = decode(&scoped).unwrap();
        assert!(state.goals[0].plan.publishes_to("微博"));
        assert!(!state.goals[0].plan.publishes_to("X"));
        assert!(state.goals[1].plan.publishes_to("X"));
        assert!(decode(&scoped.replace("qcopc.v2", "qcopc.future")).is_err());
    }

    #[test]
    fn deadline_snapshots_cannot_be_read_as_open_ended_campaigns() {
        #[derive(serde::Deserialize)]
        enum OlderSnapshot {
            #[serde(rename = "qcopc.v2")]
            V2(serde::de::IgnoredAny),
        }
        let mut ledger = Ledger::default();
        let end = crate::domain::now() + 60;
        let mut timed = plan("flash");
        timed.auto_publish = true;
        timed.publish_target = "demo".into();
        timed.publish_until = Some(end);
        ledger.create(timed, "", &["微博".into()], "demo").unwrap();
        for expired in [false, true] {
            ledger.goals[0].publish_expired = expired;
            let text = encode(&ledger).unwrap();
            assert!(serde_json::from_str::<OlderSnapshot>(&text).is_err());
            assert!(serde_json::from_str::<Ledger>(&text).is_err());
            let restored = decode(&text).unwrap();
            assert_eq!(restored.goals[0].plan.publish_until, Some(end));
            assert_eq!(restored.goals[0].publish_expired, expired);
        }
    }

    #[test]
    fn full_ledger_rejects_only_new_work_and_keeps_both_snapshots_consistent() {
        let store = Store::memory().unwrap();
        store
            .change(|l| {
                l.create(plan("g1"), "", &[], "")?;
                l.assign(brief("a1"), "local")
            })
            .unwrap();
        let saved = store.read(|l| serde_json::to_string(l).unwrap());
        let limit = saved.len() - 1;
        assert_eq!(
            store.change_with_limit(limit, |l| l.create(plan("g2"), "", &[], "")),
            Err(FULL.into())
        );
        assert_eq!(
            store.change_with_limit(limit, |l| l.assign(brief("a2"), "local")),
            Err(FULL.into())
        );
        assert_eq!(store.read(|l| serde_json::to_string(l).unwrap()), saved);
        let raw: String = store
            .inner
            .lock()
            .unwrap()
            .0
            .query_row("SELECT state FROM ledger WHERE id=1", [], |row| row.get(0))
            .unwrap();
        assert_eq!(raw, saved);
        store
            .change_with_limit(limit, |l| {
                l.create(plan("g1"), "", &[], "")?;
                l.assign(brief("a1"), "local")
            })
            .unwrap();
        store
            .change_with_limit(limit, |l| {
                l.paused = true;
                l.log("", "暂停", "warn");
                l.assignments[0].result = "成果".repeat(1000);
                l.assignments[0].stage = Stage::Done;
                l.jobs[0].receipt = "confirmed".into();
                Ok(())
            })
            .unwrap();
        store.read(|l| {
            assert!(l.paused);
            assert_eq!((l.goals.len(), l.assignments.len()), (1, 1));
            assert_eq!(l.assignments[0].stage, Stage::Done);
            assert_eq!(l.jobs[0].receipt, "confirmed");
        });
    }

    #[test]
    fn queued_outputs_use_capacity_before_they_are_generated() {
        let store = Store::memory().unwrap();
        let limit = 64 * 1024;
        store
            .change_with_limit(limit, |l| l.assign(brief("a1"), "local"))
            .unwrap();
        assert_eq!(
            store.change_with_limit(limit, |l| l.create(plan("g1"), "", &[], "")),
            Err(FULL.into())
        );
        store
            .change_with_limit(limit, |l| {
                l.assignments[0].stage = Stage::Done;
                Ok(())
            })
            .unwrap();
        store
            .change_with_limit(limit, |l| l.create(plan("g1"), "", &[], ""))
            .unwrap();
    }
}
