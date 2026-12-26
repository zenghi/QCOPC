use super::*;
use axum::extract::{Path, Query};
use config::decimal;
use qcopc::content::contains_private;
use reqwest::Method;

fn tg_message(v: &Value, discussion: Option<i64>) -> Option<Message> {
    let m = &v["message"];
    if m["from"]["is_bot"] != false
        || !m["sender_chat"].is_null()
        || !m["forward_origin"].is_null()
        || m["is_automatic_forward"] == true
    {
        return None;
    }
    let chat = m["chat"]["id"].as_i64()?;
    let sender = m["from"]["id"].as_i64()?;
    let kind = match m["chat"]["type"].as_str()? {
        "private" if chat > 0 && sender == chat => "私信",
        "supergroup" | "group" if Some(chat) == discussion => "讨论组",
        _ => return None,
    };
    let text = m["text"].as_str().or_else(|| m["caption"].as_str())?;
    let mid = m["message_id"].as_i64()?;
    if text.trim().is_empty() || text.len() > 32768 || mid <= 0 {
        return None;
    }
    let name = m["from"]["username"]
        .as_str()
        .map(|s| format!("@{s}"))
        .unwrap_or_else(|| sender.to_string());
    Some(Message {
        id: Uuid::new_v4().to_string(),
        platform: "Telegram".into(),
        kind: kind.into(),
        sender: name,
        chat: chat.to_string(),
        remote: mid.to_string(),
        text: text.to_owned(),
        sent_at: m["date"].as_i64()?,
        reply_status: "open".into(),
        receipt: None,
    })
}

fn masto_message(n: &Value, account: &str) -> Option<Message> {
    if n["type"] != "mention" || n["account"]["bot"] != false || n["account"]["id"] == account {
        return None;
    }
    let status = &n["status"];
    let remote = status["id"].as_str()?;
    let sender = n["account"]["acct"].as_str()?;
    if !decimal(remote)
        || sender.is_empty()
        || sender.len() > 300
        || !sender
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-@".contains(&b))
        || status["account"]["id"] != n["account"]["id"]
        || status["account"]["acct"] != sender
    {
        return None;
    }
    let text = status["content"].as_str()?;
    if text.trim().is_empty() || text.len() > 32768 {
        return None;
    }
    let kind = if status["visibility"] == "direct" {
        "私信"
    } else if status["in_reply_to_id"].is_string() {
        "评论"
    } else {
        "提及"
    };
    Some(Message {
        id: Uuid::new_v4().to_string(),
        platform: "Mastodon".into(),
        kind: kind.into(),
        sender: sender.into(),
        chat: account.into(),
        remote: remote.into(),
        text: text.to_owned(),
        sent_at: now(),
        reply_status: "open".into(),
        receipt: None,
    })
}

impl Bridge {
    async fn answer(&self, m: &Message, text: &str) -> Http<String> {
        if text.trim().is_empty()
            || text.chars().count() > 500
            || contains_private(text)
            || self.cfg.leaks(text)
            || (m.platform == "Mastodon"
                && (text.contains('@')
                    || text.chars().count() + m.sender.chars().count() + 2 > 500))
        {
            return Err(BAD);
        }
        let key = format!("reply:{}", m.id);
        let scope = self.cfg.scope(&m.platform).ok_or(BAD)?;
        if let Some(receipt) = self.db.reserve(&key, &scope, text.as_bytes())? {
            return Ok(receipt);
        }
        let result = match m.platform.as_str() {
            "Telegram" => {
                self.send_tg(
                    m.chat.parse().map_err(|_| BAD)?,
                    text,
                    None,
                    Some(m.remote.parse().map_err(|_| BAD)?),
                )
                .await
            }
            "Mastodon" => self.send_masto(&key, text, None, Some(m)).await,
            _ => return Err(BAD),
        }
        .ok_or(UPSTREAM)?;
        self.db.confirm(&key, &result)?;
        Ok(result)
    }
    // A missing opt-in retains standalone operation. Once opted in, deny on
    // any ambiguity. No sender, message, platform credential or chat ID leaves
    // the bridge in this permission check, and grants are never cached.
    async fn permit_auto_reply(&self) -> bool {
        let Some(port) = self.cfg.control_port else {
            return true;
        };
        let (Some(client), Some(token)) = (&self.control_client, &self.cfg.owner) else {
            return false;
        };
        let Ok(mut response) = client
            .get(format!("http://127.0.0.1:{port}/api/inbox/permit"))
            .bearer_auth(token)
            .send()
            .await
        else {
            return false;
        };
        if response.status() != StatusCode::OK {
            return false;
        }
        let mut raw = Vec::new();
        loop {
            match response.chunk().await {
                Ok(Some(c)) if raw.len() + c.len() <= 1024 => raw.extend_from_slice(&c),
                Ok(None) => break,
                _ => return false,
            }
        }
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Permit {
            enabled: bool,
        }
        serde_json::from_slice::<Permit>(&raw).is_ok_and(|v| v.enabled)
    }
    async fn sync_tg(&self) -> Option<Value> {
        let cfg = self.cfg.tg.as_ref()?;
        let scope = self.cfg.scope("Telegram")?;
        let mut offset = self
            .db
            .cursor(&scope)
            .ok()?
            .and_then(|v| v.parse::<i64>().ok())
            .unwrap_or(0);
        let req = self
            .telegram("getUpdates")?
            .json(&json!({"offset":offset,"limit":25,"timeout":0,"allowed_updates":["message"]}));
        let (_, v) = self.fetch(req, &[200]).await?;
        if v["ok"] != true {
            return None;
        }
        let mut batch = vec![];
        for event in v["result"].as_array()? {
            let update = event["update_id"].as_i64()?;
            if update < offset {
                continue;
            }
            offset = update.checked_add(1)?;
            if let Some(msg) = tg_message(event, cfg.discussion) {
                batch.push(msg)
            }
        }
        let fresh = self.db.insert(&scope, &offset.to_string(), &batch).ok()?;
        let mut sent = 0;
        let mut unknown = 0;
        if let Some(rule) = &self.cfg.rule {
            for m in &fresh {
                // Only fresh, exact, inbound private messages. Never a group or a backlog.
                if m.kind == "私信"
                    && m.text == rule.trigger
                    && m.sent_at > self.started
                    && m.sent_at >= now() - 120
                    && m.sent_at <= now() + 5
                    && self.permit_auto_reply().await
                    && self.db.auto_slot(&scope, &m.chat).ok()?
                {
                    if self.answer(m, &rule.reply).await.is_ok() {
                        sent += 1
                    } else {
                        unknown += 1
                    }
                }
            }
        }
        Some(json!({"added":fresh.len(),"answered":sent,"unconfirmed":unknown}))
    }
    async fn sync_masto(&self) -> Option<Value> {
        self.verify_account().await?;
        let account = &self.cfg.masto.as_ref()?.id;
        let scope = self.cfg.scope("Mastodon")?;
        let mut cursor = self.db.cursor(&scope).ok()?.unwrap_or_default();
        let mut req = self
            .mastodon(Method::GET, "/api/v1/notifications")?
            .query(&[("types[]", "mention"), ("limit", "40")]);
        if !cursor.is_empty() {
            req = req.query(&[("min_id", &cursor)])
        }
        let (_, v) = self.fetch(req, &[200]).await?;
        let mut batch = vec![];
        for n in v.as_array()? {
            let id = n["id"].as_str()?;
            if !decimal(id) {
                return None;
            }
            if (id.len(), id) > (cursor.len(), cursor.as_str()) {
                cursor = id.into()
            }
            if let Some(m) = masto_message(n, account) {
                batch.push(m)
            }
        }
        let fresh = self.db.insert(&scope, &cursor, &batch).ok()?;
        Some(json!({"added":fresh.len()}))
    }
    pub async fn refresh(&self) -> Http<Value> {
        let _lock = self
            .sync_lock
            .try_lock()
            .map_err(|_| StatusCode::CONFLICT)?;
        let (tg, md) = tokio::join!(self.sync_tg(), self.sync_masto());
        let mut status = json!({"at":now()});
        if self.cfg.tg.is_some() {
            status["Telegram"] = tg.unwrap_or(json!({"failed":true}))
        }
        if self.cfg.masto.is_some() {
            status["Mastodon"] = md.unwrap_or(json!({"failed":true}))
        }
        *self.last_sync.write().await = status.clone();
        Ok(status)
    }
}

#[derive(Deserialize, Default)]
pub struct Page {
    #[serde(default)]
    page: u32,
}
pub async fn list(State(s): State<Arc<Bridge>>, Query(page): Query<Page>) -> Http<Json<Value>> {
    let messages = s.db.list(&s.cfg, None, page.page)?;
    Ok(Json(
        json!({"wechat":s.cfg.wechat.is_some(),"items":messages,"last_sync":s.last_sync.read().await.clone(),"interval":s.cfg.interval,"auto_reply":s.cfg.rule.is_some()}),
    ))
}
pub async fn sync(State(s): State<Arc<Bridge>>, input: Input<Value>) -> Http<Json<Value>> {
    if input.map_err(|_| BAD)?.0 != json!({}) {
        return Err(BAD);
    }
    Ok(Json(s.refresh().await?))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Reply {
    text: String,
}
pub async fn reply(
    State(s): State<Arc<Bridge>>,
    Path(id): Path<String>,
    input: Input<Reply>,
) -> Http<Json<Value>> {
    let msg =
        s.db.list(&s.cfg, Some(&id), 0)?
            .pop()
            .ok_or(StatusCode::NOT_FOUND)?;
    let receipt = s.answer(&msg, &input.map_err(|_| BAD)?.text).await?;
    Ok(Json(json!({"replied":true,"receipt_id":receipt})))
}
