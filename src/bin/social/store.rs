// A permanent reservation is committed before *any* upstream write. Unknown results remain reserved.
use super::*;
use rusqlite::{params, Connection, OptionalExtension};
use std::sync::{Mutex, MutexGuard};

#[derive(Serialize, Clone)]
pub struct Message {
    pub id: String,
    pub platform: String,
    pub kind: String,
    pub sender: String,
    pub text: String,
    pub sent_at: i64,
    #[serde(skip)]
    pub chat: String,
    #[serde(skip)]
    pub remote: String,
    pub reply_status: String,
    pub receipt: Option<String>,
}

pub struct Store(Mutex<Connection>);

impl Store {
    pub fn open(db: Connection) -> Result<Self> {
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch("
         PRAGMA journal_mode=WAL;
         PRAGMA synchronous=FULL;
         CREATE TABLE IF NOT EXISTS sends (
           id TEXT PRIMARY KEY, scope TEXT NOT NULL, digest BLOB NOT NULL, receipt TEXT UNIQUE,
           created INTEGER NOT NULL DEFAULT(unixepoch()));
         CREATE TABLE IF NOT EXISTS inbox(
           id TEXT PRIMARY KEY, scope TEXT NOT NULL, platform TEXT NOT NULL, kind TEXT NOT NULL,
           sender TEXT NOT NULL, chat TEXT NOT NULL, remote TEXT NOT NULL, body TEXT NOT NULL, sent INTEGER NOT NULL,
           UNIQUE(scope,chat,remote));
         CREATE INDEX IF NOT EXISTS by_sent ON inbox(sent DESC);
         CREATE TABLE IF NOT EXISTS cursors(scope TEXT PRIMARY KEY,cursor TEXT NOT NULL);
         CREATE TABLE IF NOT EXISTS auto_limit(scope TEXT NOT NULL,chat TEXT NOT NULL,last_attempt INTEGER NOT NULL,
             PRIMARY KEY(scope,chat));")?;
        Ok(Self(Mutex::new(db)))
    }
    fn db(&self) -> Http<MutexGuard<'_, Connection>> {
        self.0.lock().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)
    }
    pub fn reserve(&self, id: &str, scope: &str, payload: &[u8]) -> Http<Option<String>> {
        let db = self.db()?;
        let digest = ring::digest::digest(&ring::digest::SHA256, payload);
        let key = params![id, scope, digest.as_ref()];
        if db
            .execute(
                "INSERT INTO sends(id,scope,digest) VALUES(?1,?2,?3) ON CONFLICT(id) DO NOTHING",
                key,
            )
            .map_err(db_error)?
            == 1
        {
            return Ok(None);
        }
        let saved:Option<String>=db.query_row("SELECT receipt FROM sends WHERE id=?1 AND scope=?2 AND digest=?3 AND receipt IS NOT NULL",
            key,|row|row.get(0)).optional().map_err(db_error)?;
        saved.map(Some).ok_or(StatusCode::CONFLICT)
    }
    pub fn confirm(&self, id: &str, receipt: &str) -> Http<()> {
        if self
            .db()?
            .execute(
                "UPDATE sends SET receipt=?2 WHERE id=?1 AND receipt IS NULL",
                params![id, receipt],
            )
            .map_err(db_error)?
            == 1
        {
            Ok(())
        } else {
            Err(StatusCode::CONFLICT)
        }
    }
    pub fn cursor(&self, scope: &str) -> Http<Option<String>> {
        self.db()?
            .query_row(
                "SELECT cursor FROM cursors WHERE scope=?1",
                [scope],
                |row| row.get(0),
            )
            .optional()
            .map_err(db_error)
    }
    // Only acknowledge a Telegram batch after every accepted item is durable.
    pub fn insert(&self, scope: &str, cursor: &str, rows: &[Message]) -> Http<Vec<Message>> {
        let mut db = self.db()?;
        let tx = db.transaction().map_err(db_error)?;
        let mut fresh = vec![];
        for m in rows {
            let changes = tx
                .execute(
                    "INSERT INTO inbox(id,scope,platform,kind,sender,chat,remote,body,sent)
               VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9) ON CONFLICT(scope,chat,remote) DO NOTHING",
                    params![
                        m.id, scope, m.platform, m.kind, m.sender, m.chat, m.remote, m.text,
                        m.sent_at
                    ],
                )
                .map_err(db_error)?;
            if changes == 1 {
                fresh.push(m.clone());
            }
        }
        tx.execute("INSERT INTO cursors(scope,cursor) VALUES(?1,?2) ON CONFLICT(scope) DO UPDATE SET cursor=excluded.cursor",
            params![scope,cursor]).map_err(db_error)?;
        tx.commit().map_err(db_error)?;
        Ok(fresh)
    }
    pub fn auto_slot(&self, scope: &str, chat: &str) -> Http<bool> {
        self.db()?.execute("INSERT INTO auto_limit(scope,chat,last_attempt) VALUES(?1,?2,unixepoch())
        ON CONFLICT(scope,chat) DO UPDATE SET last_attempt=unixepoch() WHERE last_attempt<=unixepoch()-86400",
          params![scope,chat]).map(|n|n==1).map_err(db_error)
    }
    pub fn list(&self, cfg: &Config, id: Option<&str>, page: u32) -> Http<Vec<Message>> {
        let db = self.db()?;
        let mut stmt=db.prepare("SELECT i.id,i.platform,i.kind,i.sender,i.chat,i.remote,i.body,i.sent,s.id IS NOT NULL,s.receipt
           FROM inbox i LEFT JOIN sends s ON s.id='reply:'||i.id
           WHERE i.scope IN (?1,?2) AND (?3 IS NULL OR i.id=?3) ORDER BY i.sent DESC, i.rowid DESC LIMIT 50 OFFSET ?4").map_err(db_error)?;
        let rows = stmt
            .query_map(
                params![
                    cfg.scope("Telegram"),
                    cfg.scope("Mastodon"),
                    id,
                    50 * i64::from(page)
                ],
                |r| {
                    let tried: bool = r.get(8)?;
                    let receipt: Option<String> = r.get(9)?;
                    let reply_status = if receipt.is_some() {
                        "sent"
                    } else if tried {
                        "unknown"
                    } else {
                        "open"
                    }
                    .into();
                    Ok(Message {
                        id: r.get(0)?,
                        platform: r.get(1)?,
                        kind: r.get(2)?,
                        sender: r.get(3)?,
                        chat: r.get(4)?,
                        remote: r.get(5)?,
                        text: r.get(6)?,
                        sent_at: r.get(7)?,
                        reply_status,
                        receipt,
                    })
                },
            )
            .map_err(db_error)?;
        rows.collect::<rusqlite::Result<Vec<_>>>().map_err(db_error)
    }
}
fn db_error(_: rusqlite::Error) -> StatusCode {
    StatusCode::INTERNAL_SERVER_ERROR
}
