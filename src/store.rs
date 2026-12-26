//! One writer, one durable ledger. Only publish an in-memory change after SQLite
//! acknowledges it. A process crash can never roll back the intent to publish
//! after a request was sent. All external I/O is outside the transaction.
use crate::domain::{Ledger, Validation};
use anyhow::{Context, Result};
use rusqlite::{Connection, OptionalExtension};
use std::{
    fs::{File, OpenOptions},
    path::Path,
    sync::Mutex,
};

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
            CREATE TABLE IF NOT EXISTS ledger(id INTEGER PRIMARY KEY CHECK (id=1), state TEXT NOT NULL);")?;
        let text = conn
            .query_row("SELECT state FROM ledger WHERE id=1", [], |r| {
                r.get::<_, String>(0)
            })
            .optional()?;
        let state = match text {
            None => Ledger::default(),
            Some(t) => serde_json::from_str(&t).context("数据库格式无效，保留原文件并停止")?,
        };
        Ok(Self {
            inner: Mutex::new((conn, state)),
            _file_lock: lock,
        })
    }
    pub fn read<R>(&self, f: impl FnOnce(&Ledger) -> R) -> R {
        f(&self.inner.lock().expect("ledger lock poisoned").1)
    }
    pub fn change<R>(&self, f: impl FnOnce(&mut Ledger) -> Validation<R>) -> Validation<R> {
        let mut guard = self.inner.lock().expect("ledger lock poisoned");
        let mut next = guard.1.clone();
        let result = f(&mut next)?;
        let text = serde_json::to_string(&next).map_err(|_| "存储序列化失败")?;
        guard.0.execute("INSERT INTO ledger VALUES(1,?1) ON CONFLICT(id) DO UPDATE SET state=excluded.state",[text])
        .map_err(|err|{eprintln!("SQLite write failed: {err}");"写入失败，本次变更未生效"})?;
        guard.1 = next;
        Ok(result)
    }
}
