//! Stripe snapshot webhooks. The signature covers the unmodified body. No
//! provider request, personal data or authentication token is stored in SQLite.
use super::{
    config::{hex, Billing, Configured, Tenant},
    now,
};
use axum::http::StatusCode;
use ring::hmac;
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{path::Path, sync::Mutex, time::Duration};

pub(super) struct Ledger(Mutex<Connection>);

#[derive(Deserialize)]
struct Event {
    id: String,
    #[serde(rename = "type")]
    kind: String,
    created: i64,
    livemode: bool,
    data: Payload,
}
#[derive(Deserialize)]
struct Payload {
    object: Value,
}

fn verify(header: &str, raw: &[u8], secret: &str, current: i64) -> bool {
    let mut timestamp = None;
    let mut signatures = Vec::new();
    for part in header.split(',') {
        match part.trim().split_once('=') {
            Some(("t", s)) if timestamp.is_none() => timestamp = Some(s),
            Some(("t", _)) => return false,
            Some(("v1", s)) => {
                if let Some(sig) = hex::<32>(s) {
                    signatures.push(sig)
                }
            }
            _ => {}
        }
    }
    let Some(timestamp) = timestamp else {
        return false;
    };
    if !timestamp.bytes().all(|b| b.is_ascii_digit())
        || !timestamp
            .parse::<i64>()
            .is_ok_and(|t| current.abs_diff(t) <= 300)
        || signatures.is_empty()
        || signatures.len() > 8
    {
        return false;
    }
    let mut signed = timestamp.as_bytes().to_vec();
    signed.push(b'.');
    signed.extend_from_slice(raw);
    let key = hmac::Key::new(hmac::HMAC_SHA256, secret.as_bytes());
    signatures
        .iter()
        .any(|sig| hmac::verify(&key, &signed, sig).is_ok())
}

fn provider_id(v: &Value) -> Option<&str> {
    v.as_str().or_else(|| v["id"].as_str())
}

// Legacy Stripe snapshots put current_period_end on the subscription. Recent
// versions expose a billing period on each subscription item instead.
fn entitlement(event: &Event, price: &str) -> (&'static str, i64) {
    let sub = &event.data.object;
    if event.kind == "customer.subscription.deleted" || sub["status"] == "canceled" {
        return ("canceled", 0);
    }
    if event.kind == "customer.subscription.paused" || !sub["pause_collection"].is_null() {
        return ("paused", 0);
    }
    let status = match sub["status"].as_str() {
        Some("active") => "active",
        Some("trialing") => "trialing",
        Some("past_due") => return ("past_due", 0),
        _ => return ("inactive", 0),
    };
    let Some(item) = sub["items"]["data"].as_array().and_then(|items| {
        items.iter().find(|i| {
            provider_id(&i["price"]) == Some(price) && i["quantity"].as_i64().unwrap_or(1) > 0
        })
    }) else {
        return ("price_mismatch", 0);
    };
    let mut until = item["current_period_end"]
        .as_i64()
        .or_else(|| sub["current_period_end"].as_i64())
        .unwrap_or_default();
    if status == "trialing" {
        until = until.min(sub["trial_end"].as_i64().unwrap_or_default());
    }
    if let Some(cutoff) = sub["cancel_at"].as_i64() {
        until = until.min(cutoff);
    }
    if until <= 0 {
        return ("inactive", 0);
    }
    (status, until)
}

impl Ledger {
    pub fn open(path: &Path) -> anyhow::Result<Self> {
        let db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA synchronous=FULL;
             CREATE TABLE IF NOT EXISTS subscriptions (
                scope TEXT NOT NULL PRIMARY KEY, observed INTEGER NOT NULL,
                status TEXT NOT NULL, expires INTEGER NOT NULL);
             CREATE TABLE IF NOT EXISTS stripe_events (
                id TEXT NOT NULL PRIMARY KEY, received INTEGER NOT NULL, scope TEXT NOT NULL);",
        )?;
        Ok(Self(Mutex::new(db)))
    }

    pub fn state(&self, tenant: &Tenant) -> Result<(bool, Value), StatusCode> {
        let (provider, status, expires) = match &tenant.billing {
            Billing::License { expires_at, .. } => ("license", "active".to_owned(), *expires_at),
            Billing::Stripe { .. } => {
                let db = self.0.lock().map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
                let (status, expires) = db
                    .query_row(
                        "SELECT status,expires FROM subscriptions WHERE scope=?1",
                        [&tenant.scope],
                        |row| Ok((row.get::<_, String>(0)?, row.get::<_, i64>(1)?)),
                    )
                    .optional()
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
                    .unwrap_or_else(|| ("pending".to_owned(), 0));
                ("stripe", status, expires)
            }
        };
        let eligible = matches!(status.as_str(), "active" | "trialing");
        let active = eligible && expires > now();
        let status = if eligible && !active {
            "expired"
        } else {
            &status
        };
        Ok((
            active,
            json!({"tenant":tenant.id,"provider":provider,"status":status,
            "expires_at":expires,"active":active}),
        ))
    }

    pub fn webhook(
        &self,
        config: &Configured,
        signature: &str,
        raw: &[u8],
    ) -> Result<&'static str, StatusCode> {
        let stripe = config.stripe.as_ref().ok_or(StatusCode::NOT_FOUND)?;
        let current = now();
        if !verify(signature, raw, &stripe.secret, current) {
            return Err(StatusCode::BAD_REQUEST);
        }
        let event: Event = serde_json::from_slice(raw).map_err(|_| StatusCode::BAD_REQUEST)?;
        if !event.id.starts_with("evt_")
            || event.id.len() > 160
            || event.created <= 0
            || event.created > current + 300
            || event.livemode != stripe.live
        {
            return Err(StatusCode::BAD_REQUEST);
        }
        if !matches!(
            event.kind.as_str(),
            "customer.subscription.created"
                | "customer.subscription.updated"
                | "customer.subscription.deleted"
                | "customer.subscription.paused"
                | "customer.subscription.resumed"
        ) {
            return Ok("ignored");
        }
        let sub = &event.data.object;
        if sub["object"] != "subscription" {
            return Err(StatusCode::BAD_REQUEST);
        }
        // Never grant access using customer-controlled metadata.
        let Some((tenant, price)) = config.tenants.values().find_map(|t| match &t.billing {
            Billing::Stripe {
                customer,
                subscription,
                price,
            } if provider_id(&sub["customer"]) == Some(customer) && sub["id"] == *subscription => {
                Some((t, price))
            }
            _ => None,
        }) else {
            return Ok("ignored");
        };
        let (status, expires) = entitlement(&event, price);
        self.record(&event, &tenant.scope, status, expires)
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)
    }

    fn record(
        &self,
        event: &Event,
        scope: &str,
        status: &str,
        expires: i64,
    ) -> anyhow::Result<&'static str> {
        let mut db = self
            .0
            .lock()
            .map_err(|_| anyhow::anyhow!("计费存储不可用"))?;
        let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
        if tx.execute(
            "INSERT INTO stripe_events(id,received,scope) VALUES(?1,?2,?3)
            ON CONFLICT(id) DO NOTHING",
            params![event.id, now(), scope],
        )? == 0
        {
            return Ok("duplicate");
        }
        // Last provider update wins. At equal timestamps, revocation or shorter
        // validity wins. A deleted subscription can only be replaced by a new ID.
        let changed = tx.execute(
            "INSERT INTO subscriptions(scope,observed,status,expires) VALUES(?1,?2,?3,?4)
             ON CONFLICT(scope) DO UPDATE SET
                observed=excluded.observed,status=excluded.status,expires=excluded.expires
             WHERE subscriptions.status <> 'canceled' AND (
                excluded.observed > subscriptions.observed OR
                (excluded.observed = subscriptions.observed AND
                    (excluded.status='canceled' OR excluded.expires<subscriptions.expires)))",
            params![scope, event.created, status, expires],
        )?;
        tx.commit()?;
        Ok(if changed == 1 { "applied" } else { "stale" })
    }
}
