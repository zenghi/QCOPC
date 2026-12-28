//! Capability based scheduling for trusted, outbound-only production nodes.
//! Model and renderer secrets never leave the machine running that tool.
use crate::{
    content::{self, Draft},
    domain::*,
    engine::Engine,
};
use anyhow::{ensure, Context, Result};
use axum::{
    extract::{DefaultBodyLimit, Path, State},
    http::{header, HeaderMap, StatusCode},
    response::{IntoResponse, Response},
    routing::{get, post},
    Json, Router,
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{BTreeMap, BTreeSet},
    env,
    path::PathBuf,
    sync::{Arc, Mutex},
};
use subtle::ConstantTimeEq;
mod media;
mod pairing;
use pairing::{Identity, Invitation};
const HEARTBEAT_TTL: i64 = 22;
const MAX_LEASE: i64 = 180;
const CAPS: [&str; 4] = ["copy", "illustrate", "poster", "video"];
const MAX_TRIES: u8 = 3;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Registration {
    name: String,
    key_env: String,
    #[serde(default)]
    daily_limit: Option<u32>,
    capabilities: Vec<String>,
}
#[derive(Serialize, Deserialize, Debug, Clone)]
struct Grant {
    // One active lease per node. Serialize repeated uploads before decoding
    // or writing any files, without holding the ledger or blocking peers.
    #[serde(skip)]
    delivery_lock: Arc<tokio::sync::Mutex<()>>,
    daily_limit: Option<u32>,
    digest: [u8; 32],
    caps: Vec<String>,
}
#[derive(Default, Clone)]
struct Presence {
    standby_models: Vec<String>,
    tools: BTreeMap<String, String>,
    pulse: Option<(String, i64)>,
    at: i64,
    caps: Vec<String>,
}
#[derive(Default, Clone)]
pub struct Fleet {
    pairing: bool,
    invites: Arc<Mutex<BTreeMap<String, Invitation>>>,
    grants: BTreeMap<String, Grant>,
    live: Arc<Mutex<BTreeMap<String, Presence>>>,
    missing_since: Arc<Mutex<BTreeMap<String, i64>>>,
    dir: PathBuf,
}
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
pub struct Pool {
    // Separate from the owner-visible task and score records. Keep only the
    // last acknowledgment per node, never the lease or the uploaded bytes.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    deliveries: BTreeMap<String, DeliveryReceipt>,
    #[serde(default)]
    paired: BTreeMap<String, Grant>,
    tasks: Vec<Work>,
    stats: BTreeMap<String, Score>,
}
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct ToolScore {
    accepted: u64,
    failed: u64,
    streak: u8,
    cooldown: i64,
    disabled: bool,
    last_success: i64,
}
impl ToolScore {
    fn restore(&mut self) {
        self.streak = 0;
        self.cooldown = 0;
        self.disabled = false;
    }
}
#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct Score {
    accepted: u64,
    failed: u64,
    // Aggregate streak is informational only. A nonzero node-wide cooldown
    // can only come from an older ledger that did not record the failed tool.
    streak: u8,
    cooldown: i64,
    disabled: bool,
    last_success: i64,
    #[serde(default)]
    day: i64,
    #[serde(default)]
    taken: u32,
    #[serde(default)]
    tools: BTreeMap<String, ToolScore>,
}
impl Score {
    fn tool(&self, cap: &str) -> ToolScore {
        self.tools.get(cap).cloned().unwrap_or_else(|| ToolScore {
            cooldown: self.cooldown,
            ..ToolScore::default()
        })
    }
    fn snapshot(&self, caps: &[String], t: i64) -> Value {
        let mut summary = json!(self);
        // Don't expose removed capabilities. Compute the cooldown flag against
        // the same clock as the scheduler, even when the device clock differs.
        let tools = caps
            .iter()
            .map(|cap| {
                let tool = self.tool(cap);
                let mut view = json!(tool);
                view["cooling"] = json!(!tool.disabled && tool.cooldown > t);
                (cap.clone(), view)
            })
            .collect();
        summary["tools"] = Value::Object(tools);
        summary
    }
    fn success(&mut self, cap: &str, t: i64) {
        self.accepted += 1;
        self.streak = 0;
        self.last_success = t;
        let tool = self.tools.entry(cap.into()).or_default();
        tool.accepted += 1;
        tool.last_success = t;
        tool.restore();
    }
    fn fail(&mut self, cap: &str, t: i64) -> bool {
        self.failed += 1;
        self.streak = self.streak.saturating_add(1);
        let tool = self.tools.entry(cap.into()).or_default();
        tool.failed += 1;
        tool.streak = tool.streak.saturating_add(1);
        if tool.streak >= 5 {
            tool.disabled = true;
            tool.cooldown = 0;
        } else if tool.streak >= 2 {
            tool.cooldown = t + 60;
        }
        tool.disabled
    }
    fn today(&self, t: i64) -> u32 {
        if self.day == t / 86400 {
            self.taken
        } else {
            0
        }
    }
    fn spent(&self, t: i64, limit: Option<u32>) -> bool {
        limit.is_some_and(|n| self.today(t) >= n)
    }
    fn charge(&mut self, t: i64) {
        self.taken = self.today(t).saturating_add(1);
        self.day = t / 86400;
    }
}
#[derive(Serialize, Deserialize, Debug, Clone)]
struct Work {
    #[serde(default, skip_serializing_if = "String::is_empty")]
    model: String,
    id: String,
    goal: String,
    job: String,
    cap: String,
    requires: String,
    state: String,
    node: String,
    lease: String,
    expires: i64,
    #[serde(default)]
    heartbeat: bool,
    attempts: u8,
    updated_at: i64,
    detail: String,
    asset: String,
    size: usize,
    hash: String,
}
impl Work {
    fn new(goal: &str, cap: &str, job: &str, requires: &str) -> Self {
        Self {
            id: id(),
            model: String::new(),
            goal: goal.into(),
            job: job.into(),
            cap: cap.into(),
            requires: requires.into(),
            state: "queued".into(),
            node: String::new(),
            lease: String::new(),
            expires: 0,
            heartbeat: false,
            attempts: 0,
            updated_at: now(),
            detail: "等待匹配在线工具".into(),
            asset: String::new(),
            size: 0,
            hash: String::new(),
        }
    }
    // Store the hard deadline durably. Heartbeats are lease-scoped and only
    // live in memory: startup already fences off all previously running work.
    fn deadline(&self, presence: Option<&Presence>) -> i64 {
        if !self.heartbeat {
            return self.expires;
        }
        let last = presence
            .and_then(|p| p.pulse.as_ref())
            .filter(|(lease, _)| lease == &self.lease)
            .map_or(self.updated_at, |(_, at)| *at);
        self.expires.min(last + HEARTBEAT_TTL)
    }
    fn running(&self) -> bool {
        self.state == "running"
    }
    fn transition(&mut self, state: &str, detail: &str) {
        self.state = state.into();
        self.detail = detail.into();
        self.updated_at = now();
        self.lease.clear();
        self.expires = 0;
        self.heartbeat = false;
    }
}
impl Pool {
    fn withdraw(&mut self, n: &str) {
        self.deliveries.remove(n);
        for w in self.tasks.iter_mut().filter(|w| w.node == n && w.running()) {
            w.transition("queued", "节点已撤销，等待重新分配");
            w.attempts = w.attempts.saturating_sub(1);
        }
    }
    pub fn pending_copy(&self, id: &str) -> bool {
        self.tasks
            .iter()
            .any(|w| w.job == id && !matches!(w.state.as_str(), "done" | "fallback"))
    }
    fn final_asset(&self, gid: &str) -> Option<&Work> {
        self.tasks.iter().find(|w| {
            w.goal == gid && matches!(w.cap.as_str(), "poster" | "video") && w.state == "done"
        })
    }
    fn invalidate(&mut self, index: usize, detail: &str) {
        let w = &mut self.tasks[index];
        w.asset.clear();
        w.hash.clear();
        w.size = 0;
        w.transition("blocked", detail);
    }
    pub fn block_output(&mut self, gid: &str, detail: &str) {
        if let Some(i) = self.tasks.iter().position(|w| {
            w.goal == gid && matches!(w.cap.as_str(), "poster" | "video") && w.state == "done"
        }) {
            self.invalidate(i, detail);
        }
    }
    pub fn media_ready(&self, gid: &str, p: &Plan) -> bool {
        p.creative.is_empty() || self.final_asset(gid).is_some()
    }
    pub fn enqueue(&mut self, gid: &str, p: &Plan, jobs: &[Job]) {
        if !p.creative.is_empty() {
            let mut source = String::new();
            if p.creative.starts_with("ai_") {
                let w = Work::new(gid, "illustrate", "", "");
                source = w.id.clone();
                self.tasks.push(w);
            }
            self.tasks.push(Work::new(
                gid,
                p.creative.trim_start_matches("ai_"),
                "",
                &source,
            ));
        }
        if p.node_copy {
            for j in jobs
                .iter()
                .filter(|j| j.goal_id == gid && j.kind == Kind::Content)
            {
                self.tasks.push(Work::new(gid, "copy", &j.id, ""));
            }
        }
    }
    fn ready(&self, w: &Work) -> bool {
        w.requires.is_empty()
            || self
                .tasks
                .iter()
                .any(|dep| dep.id == w.requires && dep.state == "done")
    }
}
impl Fleet {
    pub fn load(path: PathBuf, bridges: &mut crate::connectors::Connectors) -> Result<Self> {
        let list: Vec<Registration> =
            serde_json::from_str(&env::var("QCO_NODES").unwrap_or_else(|_| "[]".into()))
                .context("QCO_NODES 格式错误")?;
        let mut pool = Self {
            dir: path.join("assets"),
            pairing: env::var_os("QCO_TOKEN").is_some(),
            ..Self::default()
        };
        ensure!(list.len() <= 128, "节点数量超限");
        for r in list {
            ensure!(
                pairing::valid_name(&r.name) && !pool.grants.contains_key(&r.name),
                "制作节点名称无效或重复"
            );
            ensure!(pairing::valid_caps(&r.capabilities), "未知节点能力");
            ensure!(
                r.key_env.starts_with("QCO_NODE_KEY_")
                    && r.key_env
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
                "节点密钥变量须以 QCO_NODE_KEY_ 开头"
            );
            let token = env::var(&r.key_env).context("缺少节点专属令牌")?;
            ensure!(
                token.len() >= 32 && token.bytes().all(|c| c.is_ascii_graphic()),
                "节点令牌须至少 32 个随机 ASCII 字符"
            );
            bridges.reserve_node_secret(&token)?;
            ensure!(
                r.daily_limit != Some(0),
                "节点每日上限至少为 1，不限次数时省略 daily_limit"
            );
            pool.grants.insert(
                r.name,
                Grant {
                    delivery_lock: Default::default(),
                    daily_limit: r.daily_limit,
                    digest: pairing::fingerprint(&token),
                    caps: r.capabilities,
                },
            );
        }
        ensure!(
            pool.grants.keys().all(|n| !bridges.sensitive(&json!(n))),
            "名称不得含凭证"
        );
        Ok(pool)
    }
    fn enabled(&self, pool: &Pool) -> bool {
        !self.grants.is_empty() || !pool.paired.is_empty()
    }
    fn has(&self, pool: &Pool, c: &str) -> bool {
        self.all(pool).any(|(_, g)| g.caps.iter().any(|s| s == c))
    }
    pub fn validate(&self, pool: &Pool, p: &Plan) -> Validation<()> {
        if !matches!(
            p.creative.as_str(),
            "" | "poster" | "video" | "ai_poster" | "ai_video"
        ) {
            return Err("未知素材类型".into());
        }
        if p.node_copy && (p.use_models || !self.has(pool, "copy")) {
            return Err("请单独选择已接入的文案节点或主机模型".into());
        }
        if !p.creative.is_empty() {
            if !self.has(pool, p.creative.trim_start_matches("ai_"))
                || (p.creative.starts_with("ai_") && !self.has(pool, "illustrate"))
            {
                return Err("未配置对应的制作工具".into());
            }
            if !p.source_id.is_empty()
                && (p.creative.starts_with("ai_") || self.read_input(&p.source_id).is_err())
            {
                return Err("商品实拍不可用，或与 AI 背景冲突".into());
            }
            if p.auto_publish
                && p.platforms
                    .iter()
                    .any(|s| !matches!(s.as_str(), "Telegram" | "Mastodon"))
            {
                return Err("带素材实发仅支持已授权的 Telegram 和 Mastodon".into());
            }
        } else if !p.source_id.is_empty() {
            return Err("请先选择素材类型".into());
        }
        if (p.node_copy || !p.creative.is_empty())
            && (!p.safe_input() || p.request_id.trim().is_empty())
        {
            return Err("节点任务需要公开商品资料和唯一标识".into());
        }
        Ok(())
    }
    // Count only continuous absence. Don't expire a healthy backlog when
    // all suitable machines are busy, an input is pending or dispatch is paused.
    fn stalled(&self, l: &Ledger, t: i64) -> Vec<usize> {
        let live = self.live.lock().unwrap();
        let mut missing = self.missing_since.lock().unwrap();
        let mut delayed = Vec::new();
        let mut next = BTreeMap::new();
        if !l.paused {
            let mut available = BTreeSet::new();
            for (name, p) in live.iter() {
                let score = l.fleet.stats.get(name);
                let limit = self.grant(&l.fleet, name).and_then(|g| g.daily_limit);
                if score.is_some_and(|s| s.disabled || s.spent(t, limit)) {
                    continue;
                }
                if t - p.at > 18
                    && !l
                        .fleet
                        .tasks
                        .iter()
                        .any(|w| w.running() && w.node == *name && w.expires > t)
                {
                    continue;
                }
                // A temporary cooldown expires by itself. A tool disabled
                // until owner intervention must not hold up fallback forever.
                for cap in &p.caps {
                    if !score
                        .and_then(|s| s.tools.get(cap))
                        .is_some_and(|tool| tool.disabled)
                    {
                        available.insert(cap.as_str());
                    }
                }
            }
            for (i, w) in l.fleet.tasks.iter().enumerate() {
                if w.state == "queued"
                    && !available.contains(w.cap.as_str())
                    && l.fleet.ready(w)
                    && l.goals.iter().any(|g| g.id == w.goal && !g.paused)
                {
                    let since = missing.get(&w.id).copied().unwrap_or(t).max(w.updated_at);
                    next.insert(w.id.clone(), since);
                    if t - since >= 180 {
                        delayed.push(i)
                    }
                }
            }
        }
        *missing = next;
        delayed
    }
    pub fn snapshot(&self, l: &Ledger) -> Value {
        let t = now();
        let live = self.live.lock().unwrap();
        let missing = self.missing_since.lock().unwrap();
        let unrated = Score::default();
        let nodes: Vec<_> = self.all(&l.fleet).map(|(n, g)| {
            let p = live.get(n).cloned().unwrap_or_default();
            let score = l.fleet.stats.get(n).unwrap_or(&unrated);
            let current = l.fleet.tasks.iter().find(|w| w.node == *n && w.running());
            json!({
                "name": n, "last_seen": p.at, "online": t - p.at <= 18 || current.is_some(),
                "paired":l.fleet.paired.contains_key(n), "tools":p.tools, "standby_models":p.standby_models,
                "capabilities": g.caps, "active_caps": p.caps, "today": score.today(t),
                "daily_limit": g.daily_limit, "score": score.snapshot(&g.caps, t), "working": current.map(|w| w.cap.as_str())
            })
        }).collect();
        let tasks: Vec<_> = l
            .fleet
            .tasks
            .iter()
            .map(|w| {
                let mut v = json!(w);
                v.as_object_mut().unwrap().remove("lease");
                v["expires"] = json!(w.deadline(live.get(&w.node)));
                if !l.paused
                    && w.state == "queued"
                    && missing.get(&w.id).is_some_and(|since| t - since >= 30)
                    && l.goals.iter().any(|g| g.id == w.goal && !g.paused)
                {
                    v["detail"] = json!("等待可用节点，请检查对应工具或暂停状态");
                    v["waiting"] = json!(true);
                }
                v
            })
            .collect();
        json!({"pairing":self.pairing,"nodes":nodes,"tasks":tasks})
    }
    // Rank live and free agents, favor a new executor after failure. A task
    // only goes to a node that both the operator and the tool have authorized.
    fn pick(&self, l: &Ledger, name: &str, requested: &[String]) -> Option<usize> {
        if l.paused {
            return None;
        }
        let live = self.live.lock().unwrap();
        let t = now();
        let busy: BTreeSet<_> = l
            .fleet
            .tasks
            .iter()
            .filter(|w| w.running())
            .map(|w| &w.node)
            .collect();
        if busy.contains(&name.to_owned()) {
            return None;
        }
        let unrated = Score::default();
        // If only this computer can do the next video, leave ordinary copy
        // to a peer. Compare the eligible pools only for tools we can serve.
        let mut chosen = None;
        let mut smallest = usize::MAX;
        let mut eligible_caps = BTreeSet::new();
        for (i, w) in l.fleet.tasks.iter().enumerate().filter(|(_, w)| {
            // A newer poll with the same identity may have changed the
            // live capabilities. Respect this request at both lease checks.
            w.state == "queued"
                && requested.contains(&w.cap)
                && l.fleet.ready(w)
                && l.goals.iter().any(|g| g.id == w.goal && !g.paused)
        }) {
            if eligible_caps.contains(&w.cap) {
                continue;
            }
            let mut count = 0;
            let best = live
                .iter()
                .filter(|(n, p)| !busy.contains(n) && t - p.at <= 8 && p.caps.contains(&w.cap))
                .filter_map(|(n, _)| {
                    let score = l.fleet.stats.get(n).unwrap_or(&unrated);
                    let tool = score.tool(&w.cap);
                    if score.disabled
                        || tool.disabled
                        || tool.cooldown > t
                        || score.spent(t, self.grant(&l.fleet, n)?.daily_limit)
                    {
                        return None;
                    }
                    let prior_fail = w.attempts > 0 && &w.node == n;
                    // Success count alone must not starve a fresh worker.
                    // Penalize observed failures, then spread equally reliable
                    // work across the day's least-used eligible machines.
                    let failure_rate = tool.failed * 100 / (tool.accepted + tool.failed + 3);
                    Some((
                        (
                            prior_fail,
                            tool.streak,
                            failure_rate,
                            score.today(t),
                            // Break equivalent bids in favor of the caller.
                            // Never wait for a particular machine's next poll.
                            n.as_str() != name,
                        ),
                        n,
                    ))
                })
                .inspect(|_| count += 1)
                .min_by_key(|x| x.0);
            if best.is_some_and(|(_, n)| n == name) {
                eligible_caps.insert(&w.cap);
                if count < smallest {
                    smallest = count;
                    chosen = Some(i);
                }
                if smallest == 1 || eligible_caps.len() == requested.len() {
                    break;
                }
            }
        }
        chosen
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Claim {
    #[serde(default)]
    standby_models: Vec<String>,
    capabilities: Vec<String>,
    #[serde(default)]
    heartbeat: bool,
    #[serde(default)]
    tools: BTreeMap<String, String>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Finish {
    id: String,
    lease: String,
    #[serde(default)]
    draft: Option<Draft>,
    #[serde(default)]
    data_base64: Option<String>,
    #[serde(default)]
    failed: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct DeliveryReceipt {
    task: String,
    fingerprint: [u8; 32],
    expires: i64,
    accepted: bool,
}

impl Finish {
    fn fingerprint(&self, credential: &[u8; 32]) -> [u8; 32] {
        use ring::digest::{Context, SHA256};
        // Normalize the parsed fields, binding this result to both the
        // lease and the authenticated device. Avoid a second large base64 copy.
        let mut digest = Context::new(&SHA256);
        digest.update(credential);
        let metadata = (
            &self.id,
            &self.lease,
            &self.draft,
            self.failed,
            self.data_base64.is_some(),
        );
        digest.update(&serde_json::to_vec(&metadata).expect("serializable node result"));
        if let Some(data) = &self.data_base64 {
            digest.update(data.as_bytes());
        }
        digest.finish().as_ref().try_into().unwrap()
    }
}

impl DeliveryReceipt {
    fn replay(&self, fingerprint: &[u8; 32], t: i64) -> Option<bool> {
        (self.expires > t && bool::from(self.fingerprint.ct_eq(fingerprint)))
            .then_some(self.accepted)
    }
}

impl Engine {
    fn node_claim(&self, identity: &Identity, c: Claim) -> Validation<Value> {
        let n = &identity.name;
        let invalid = |label: &str| {
            label.trim().is_empty()
                || label.chars().count() > 80
                || label.contains(char::is_control)
                || label.contains("://")
                || self.bridges.sensitive(&json!(label))
        };
        if c.tools.len() > CAPS.len()
            || c.tools
                .iter()
                .any(|(cap, label)| !c.capabilities.contains(cap) || invalid(label))
            || c.standby_models.len() > 5
            || c.standby_models.iter().enumerate().any(|(i, m)| {
                c.tools.get("copy").is_none_or(|primary| primary == m)
                    || invalid(m)
                    || c.standby_models[..i].contains(m)
            })
        {
            return Err("请只报告已启用工具的公开名称".into());
        }
        self.store.read(|l| -> Validation<()> {
            let allowed = &identity.verify(&self.fleet, &l.fleet)?.caps;
            if (!c.capabilities.is_empty() && !pairing::valid_caps(&c.capabilities))
                || c.capabilities.iter().any(|s| !allowed.contains(s))
            {
                return Err("节点越权申请工具".into());
            }
            let mut live = self.fleet.live.lock().unwrap();
            let p = live.entry(n.clone()).or_default();
            p.at = now();
            p.caps = c.capabilities.clone();
            p.tools = c.tools.clone();
            p.standby_models = c.standby_models;
            Ok(())
        })?;
        if !self
            .store
            .read(|l| self.fleet.pick(l, n, &c.capabilities).is_some())
        {
            return Ok(json!({"task":null}));
        }
        self.store.change(|l| {
            identity.verify(&self.fleet,&l.fleet)?;
            let Some(i)=self.fleet.pick(l,n,&c.capabilities) else { return Ok(json!({"task":null})) };
            let w=&l.fleet.tasks[i];
            let g=l.goals.iter().find(|g|g.id==w.goal).ok_or("找不到目标")?;
            let p=&g.plan;
            let platform=l.jobs.iter().find(|j|j.id==w.job).map(|j|j.platform.clone());
            // Validate parent bytes before granting a lease. A corrupt input must
            // block the parent instead of penalizing the next production node.
            let mut source = None;
            if matches!(w.cap.as_str(), "poster" | "video") {
                let parent = if w.requires.is_empty() { None } else {
                    Some(l.fleet.tasks.iter().position(|item|item.id==w.requires).ok_or("素材依赖丢失")?)
                };
                let bytes = if let Some(k) = parent {
                    Some(self.fleet.verified(&l.fleet.tasks[k]))
                } else if !p.source_id.is_empty() {
                    Some(self.fleet.read_input(&p.source_id))
                } else { None };
                match bytes {
                    Some(Ok(data))=>source=Some(media::encode(&data)),
                    Some(Err(_))=>{
                        let why= if parent.is_some() {"AI 配图缺失或校验失败，请重试制作"} else {"商品原图缺失或校验失败，请恢复原文件后重试"};
                        let gid=w.goal.clone();
                        l.fleet.invalidate(parent.unwrap_or(i), why);
                        l.log(&gid,why,"warn");
                        return Ok(json!({"task":null}));
                    }
                    None=>{}
                }
            }
            let w=&mut l.fleet.tasks[i];
            // Reserve once in the same durable write as the lease. Failed,
            // abandoned or revoked work can already have cost money.
            l.fleet.stats.entry(n.into()).or_default().charge(now());
            // Reassignment fences the previous lease, even if that lease
            // ended in a rejection whose response went missing.
            let t = now();
            l.fleet.deliveries.retain(|node, receipt| {
                node != n && receipt.task != w.id && receipt.expires > t
            });
            w.attempts+=1;
            w.transition("running","节点执行中");
            w.node=n.to_string();
            w.lease=id();
            w.expires=w.updated_at+MAX_LEASE;
            w.heartbeat=c.heartbeat;
            if w.cap=="copy" { w.model=c.tools.get("copy").cloned().unwrap_or_default(); }
            let seed=platform.as_ref().map(|channel|content::generate(channel,&p.product,&p.selling_points,&p.audience,p.price_cents));
            let mut task=json!({"id":w.id,"lease":w.lease,"capability":w.cap,"platform":platform,"product":p.product,"selling_points":p.selling_points,"audience":p.audience,"price_cents":p.price_cents,"draft":seed,"ai":p.creative.starts_with("ai_")});
            if w.heartbeat {
                task["retry_delivery"] = json!(true);
            }
            if w.cap=="copy" && !p.campaign_brief.is_empty() {
                task["campaign_brief"]=json!(p.campaign_brief);
            }
            if let Some(b64)=source{task["source_base64"]=json!(b64);}
            Ok(json!({"task":task}))
        })
    }
    pub fn recover_fleet(&self, startup: bool) -> Validation<()> {
        let t = now();
        let expire = |w: &Work| {
            w.running()
                && (startup || w.deadline(self.fleet.live.lock().unwrap().get(&w.node)) <= t)
        };
        if !self
            .store
            .read(|l| !self.fleet.stalled(l, t).is_empty() || l.fleet.tasks.iter().any(expire))
        {
            return Ok(());
        }
        self.store.change(|l| {
            for i in self.fleet.stalled(l, t) {
                let w = &mut l.fleet.tasks[i];
                if w.cap == "copy" {
                    w.transition("fallback", "180 秒无可用节点，已切回主机模板")
                } else {
                    w.transition("blocked", "180 秒无可用节点，请检查设备后重试")
                }
                let (gid, note) = (w.goal.clone(), format!("{} · {}", label(&w.cap), w.detail));
                l.log(&gid, note, "warn");
            }
            let indices: Vec<_> = l
                .fleet
                .tasks
                .iter()
                .enumerate()
                .filter(|(_, w)| expire(w))
                .map(|(i, _)| i)
                .collect();
            for i in indices {
                let w = &l.fleet.tasks[i];
                let why = if w.heartbeat && !startup && w.expires > t {
                    "节点心跳中断，执行权已收回"
                } else {
                    "节点执行中断或超时"
                };
                failure(l, i, why)
            }
            Ok(())
        })
    }
    async fn node_complete(&self, identity: &Identity, r: Finish) -> Validation<bool> {
        let n = &identity.name;
        let lock = self.store.read(|l| {
            identity
                .verify(&self.fleet, &l.fleet)
                .map(|g| g.delivery_lock.clone())
        })?;
        let _guard = lock.lock().await;
        let fingerprint = r.fingerprint(&identity.digest);
        if let Some(accepted) = self.store.read(|l| -> Validation<Option<bool>> {
            identity.verify(&self.fleet, &l.fleet)?;
            Ok(l.fleet
                .deliveries
                .get(n)
                .and_then(|ack| ack.replay(&fingerprint, now())))
        })? {
            return Ok(accepted);
        }
        let index = |l: &Ledger, r: &Finish| {
            l.fleet.tasks.iter().position(|w| {
                w.id == r.id
                    && &w.node == n
                    && w.running()
                    && w.lease == r.lease
                    && w.deadline(self.fleet.live.lock().unwrap().get(n)) > now()
            })
        };
        let w = self
            .store
            .read(|l| index(l, &r).map(|i| l.fleet.tasks[i].clone()))
            .ok_or("任务执行权已变更")?;
        let asset = if r.failed || w.cap == "copy" {
            None
        } else if let Some(data) = &r.data_base64 {
            self.fleet
                .save_output(&w.cap, data)
                .map_err(|_| crate::store::WRITE_FAILED)?
        } else {
            None
        };
        let accepted = self.store.change(|l| {
            identity.verify(&self.fleet, &l.fleet)?;
            let i = index(l, &r).ok_or("任务执行权已变更")?;
            let accepted = self.accept_delivery(l, i, &w, r, asset.as_ref());
            if w.heartbeat {
                l.fleet.deliveries.insert(
                    n.clone(),
                    DeliveryReceipt {
                        task: w.id,
                        fingerprint,
                        accepted,
                        expires: now() + MAX_LEASE,
                    },
                );
            }
            Ok(accepted)
        })?;
        if let Some(output) = asset {
            output.commit();
        }
        Ok(accepted)
    }
    fn accept_delivery(
        &self,
        l: &mut Ledger,
        i: usize,
        w: &Work,
        r: Finish,
        asset: Option<&media::PendingOutput>,
    ) -> bool {
        let n = &w.node;
        if w.cap == "copy" {
            let valid = r.draft.as_ref().is_some_and(|d| {
                let Some(j) = l.jobs.iter().find(|j| j.id == w.job) else {
                    return false;
                };
                let Some(g) = l.goals.iter().find(|g| g.id == w.goal) else {
                    return false;
                };
                !r.failed
                    && j.status == Status::Queued
                    && d.body.contains(g.plan.product.trim())
                    && content::inspect(&j.platform, d).is_empty()
                    && content::inspect_price(d, g.plan.price_cents).is_empty()
                    && !self.bridges.sensitive(&json!(d))
            });
            if !valid {
                failure(l, i, "文案未通过验收");
                return false;
            }
            let j = l.jobs.iter_mut().find(|j| j.id == w.job).unwrap();
            j.draft = r.draft;
            j.model = if w.model.is_empty() {
                "节点 AI".into()
            } else {
                w.model.clone()
            };
            j.worker = n.clone();
            j.attempts = w.attempts.into();
            j.transition(Status::Review, "已由文案节点起草，等待复验");
        } else if let Some(output) = asset {
            output.attach(&mut l.fleet.tasks[i]);
        } else {
            failure(l, i, "制作失败或素材格式不符");
            return false;
        }
        l.fleet.tasks[i].transition("done", "已通过节点交付检查");
        l.fleet
            .stats
            .entry(n.clone())
            .or_default()
            .success(&w.cap, now());
        l.log(&w.goal, format!("{n} · {} 已交付", label(&w.cap)), "ok");
        true
    }
}

fn label(cap: &str) -> &str {
    match cap {
        "illustrate" => "AI 配图",
        "copy" => "AI 文案",
        "poster" => "海报",
        "video" => "短视频",
        _ => "未知",
    }
}
fn failure(l: &mut Ledger, i: usize, why: &str) {
    let w = &mut l.fleet.tasks[i];
    let stats = l.fleet.stats.entry(w.node.clone()).or_default();
    let retired = stats.fail(&w.cap, now());
    if w.attempts < MAX_TRIES {
        w.transition("queued", "未通过，已重新分派")
    } else if w.cap == "copy" {
        w.transition("fallback", "多次失败，切回主机模板")
    } else {
        w.transition("blocked", "多次失败，已停止调用。检查节点后可重试")
    }
    let gid = w.goal.clone();
    let suffix = if retired {
        " · 连续失败 5 次，已停用该工具"
    } else if stats.tools[&w.cap].streak >= 2 {
        " · 该工具暂停派工 60 秒"
    } else {
        ""
    };
    let note = format!(
        "{} · {} · {why} · {}{suffix}",
        w.node,
        label(&w.cap),
        w.detail
    );
    l.log(&gid, note, "warn");
}

fn response(result: Validation<Value>) -> Response {
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => (StatusCode::BAD_REQUEST, Json(json!({"error":e}))).into_response(),
    }
}
async fn claim(
    State(e): State<Engine>,
    axum::Extension(identity): axum::Extension<Identity>,
    Json(c): Json<Claim>,
) -> Response {
    response(e.node_claim(&identity, c))
}
async fn finish(
    State(e): State<Engine>,
    axum::Extension(identity): axum::Extension<Identity>,
    Json(c): Json<Finish>,
) -> Response {
    match e.node_complete(&identity, c).await {
        Err(error) if error == crate::store::WRITE_FAILED => (
            StatusCode::SERVICE_UNAVAILABLE,
            Json(json!({"error":error})),
        )
            .into_response(),
        result => response(result.map(|accepted| json!({"ok":true,"accepted":accepted}))),
    }
}
#[derive(Deserialize)]
#[serde(untagged, deny_unknown_fields)]
enum SetEnabled {
    Node { enabled: bool },
    Tool { enabled: bool, capability: String },
}
async fn control(
    State(e): State<Engine>,
    Path(n): Path<String>,
    Json(c): Json<SetEnabled>,
) -> Response {
    response(
        e.store
            .change(|l| {
                let grant = e.fleet.grant(&l.fleet, &n).ok_or("未注册节点")?;
                if let SetEnabled::Tool { capability, .. } = &c {
                    if !grant.caps.contains(capability) {
                        return Err("只能恢复该设备已注册的工具".into());
                    }
                }
                let score = l.fleet.stats.entry(n.clone()).or_default();
                let enabled = match c {
                    SetEnabled::Tool {
                        enabled,
                        capability,
                    } => {
                        if !enabled {
                            return Err("只能恢复该设备已注册的工具".into());
                        }
                        if score.disabled {
                            return Err("请先启用设备".into());
                        }
                        let current = score.tool(&capability);
                        if !current.disabled && current.cooldown <= now() {
                            return Ok(());
                        }
                        score.tools.entry(capability.clone()).or_default().restore();
                        l.log(
                            "",
                            format!("{n} · {} 已恢复派工", label(&capability)),
                            "info",
                        );
                        return Ok(());
                    }
                    SetEnabled::Node { enabled } => enabled,
                };
                score.disabled = !enabled;
                if !enabled {
                    l.fleet.withdraw(&n);
                }
                l.log(
                    "",
                    format!("节点 {n} 已{}", if enabled { "启用" } else { "停用" }),
                    "info",
                );
                Ok(())
            })
            .map(|_| e.snapshot()),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Retry {}
async fn retry(State(e): State<Engine>, Path(id): Path<String>, Json(_): Json<Retry>) -> Response {
    response(
        e.store
            .change(|l| {
                let w = l
                    .fleet
                    .tasks
                    .iter_mut()
                    .find(|w| w.id == id && w.state == "blocked")
                    .ok_or("仅可重试受阻的素材任务")?;
                w.attempts = 0;
                w.transition("queued", "已重新排队");
                Ok(())
            })
            .map(|_| e.snapshot()),
    )
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Heartbeat {
    id: String,
    lease: String,
}

async fn heartbeat(
    State(e): State<Engine>,
    axum::Extension(identity): axum::Extension<Identity>,
    Json(h): Json<Heartbeat>,
) -> Response {
    response(e.store.read(|l| {
        let mut live = e.fleet.live.lock().unwrap();
        let p = live.get_mut(&identity.name).ok_or("设备未上线")?;
        let t = now();
        let w = l
            .fleet
            .tasks
            .iter()
            .find(|w| {
                w.heartbeat
                    && w.running()
                    && w.node == identity.name
                    && w.id == h.id
                    && w.lease == h.lease
                    && w.deadline(Some(p)) > t
            })
            .ok_or("任务执行权已变更")?;
        p.at = t;
        p.pulse = Some((w.lease.clone(), t));
        Ok(json!({"ok":true,"expires":w.deadline(Some(p))}))
    }))
}
pub fn routes() -> Router<Engine> {
    Router::new()
        .merge(pairing::routes())
        .route(
            "/api/node/heartbeat",
            post(heartbeat).layer(DefaultBodyLimit::max(1024)),
        )
        .route(
            "/api/node/claim",
            post(claim).layer(DefaultBodyLimit::max(8192)),
        )
        .route("/api/node/finish", post(finish))
        .route("/api/fleet/nodes/{name}", post(control))
        .route("/api/fleet/retry/{id}", post(retry))
        .route("/api/fleet/upload", post(media::upload))
        .route("/api/fleet/assets/{id}", get(media::download))
        .route(
            "/fleet.js",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/javascript; charset=utf-8")],
                    include_str!("../web/fleet.js"),
                )
            }),
        )
        .route(
            "/fleet.css",
            get(async || {
                (
                    [(header::CONTENT_TYPE, "text/css; charset=utf-8")],
                    include_str!("../web/fleet.css"),
                )
            }),
        )
        .layer(DefaultBodyLimit::max(12 * 1024 * 1024))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn delivery_receipts_bind_the_result_lease_and_credential_until_expiry() {
        let mut result = Finish {
            id: id(),
            lease: id(),
            draft: None,
            data_base64: Some("one".into()),
            failed: false,
        };
        let key = [42; 32];
        let receipt = DeliveryReceipt {
            task: result.id.clone(),
            fingerprint: result.fingerprint(&key),
            accepted: true,
            expires: 500,
        };
        assert_eq!(receipt.replay(&result.fingerprint(&key), 499), Some(true));
        assert_eq!(receipt.replay(&result.fingerprint(&key), 500), None);
        assert_eq!(receipt.replay(&result.fingerprint(&[0; 32]), 499), None);
        result.data_base64 = Some("two".into());
        assert_eq!(receipt.replay(&result.fingerprint(&key), 499), None);
        result.data_base64 = Some("one".into());
        result.lease = id();
        assert_eq!(receipt.replay(&result.fingerprint(&key), 499), None);
    }

    #[test]
    fn only_the_current_lease_can_extend_the_heartbeat_deadline() {
        let mut task = Work::new("g", "copy", "j", "");
        task.transition("running", "test");
        task.lease = id();
        task.updated_at = 100;
        task.expires = 280;
        let mut p = Presence {
            at: 119,
            ..Default::default()
        };
        // Clients without heartbeat support retain the original hard limit.
        assert_eq!(task.deadline(Some(&p)), 280);
        task.heartbeat = true;
        assert_eq!(task.deadline(None), 122);
        p.pulse = Some((id(), 118));
        assert_eq!(task.deadline(Some(&p)), 122);
        p.pulse = Some((task.lease.clone(), 118));
        assert_eq!(task.deadline(Some(&p)), 140);
        p.pulse = Some((task.lease.clone(), 267));
        assert_eq!(task.deadline(Some(&p)), 280);
    }

    #[test]
    fn old_node_limits_survive_upgrade_without_guessing_which_tool_failed() {
        let mut score: Score = serde_json::from_value(json!({
            "accepted":7,"failed":2,"streak":2,"cooldown":90,"disabled":true,
            "last_success":10,"day":0,"taken":9
        }))
        .unwrap();
        assert!(score.disabled && score.spent(65, Some(9)));
        let caps = vec!["copy".into(), "poster".into()];
        let view = score.snapshot(&caps, 89);
        assert_eq!(view["tools"]["copy"]["cooling"], true);
        assert_eq!(view["tools"]["poster"]["cooling"], true);
        assert_eq!(view["tools"]["copy"]["failed"], 0);
        assert_eq!(view["tools"]["poster"]["streak"], 0);
        assert_eq!(score.snapshot(&caps, 90)["tools"]["copy"]["cooling"], false);
        score.tools.entry("copy".into()).or_default().restore();
        let view = score.snapshot(&caps, 89);
        assert_eq!(view["tools"]["copy"]["cooling"], false);
        assert_eq!(view["tools"]["poster"]["cooling"], true);
        assert!(score.disabled);
        score.success("video", 91);
        assert!(score.snapshot(&caps, 91)["tools"].get("video").is_none());
        assert_eq!(score.accepted, 8);
    }

    #[test]
    fn claims_and_reliability_are_scoped_to_the_requested_tool() {
        let mut pool = Fleet::default();
        let mut ledger = Ledger::default();
        let plan =
            serde_json::from_value(json!({"title":"新品","product":"手表","price_cents":900,
            "cost_cents":200,"margin_pct":10,"stock":50,"platforms":["微博"],
            "node_copy":true,"creative":"poster","request_id":"example"}))
            .unwrap();
        ledger.create(plan, "", &[], "").unwrap();
        let t = now();
        let copy = vec!["copy".into()];
        let poster = vec!["poster".into()];
        let both = vec!["poster".into(), "copy".into()];
        for n in ["a", "b"] {
            pool.grants.insert(
                n.into(),
                Grant {
                    delivery_lock: Default::default(),
                    digest: pairing::fingerprint(&id()),
                    caps: both.clone(),
                    daily_limit: None,
                },
            );
        }
        let presence = |caps| Presence {
            at: t,
            caps,
            ..Default::default()
        };
        pool.live
            .lock()
            .unwrap()
            .insert("a".into(), presence(poster.clone()));
        // This copy-only poll must not receive a photo if a newer poll with
        // the same key registered an entirely different tool meanwhile.
        assert_eq!(pool.pick(&ledger, "a", &copy), None);
        assert_eq!(pool.pick(&ledger, "a", &poster), Some(0));
        pool.live
            .lock()
            .unwrap()
            .insert("a".into(), presence(both.clone()));
        pool.live
            .lock()
            .unwrap()
            .insert("b".into(), presence(both.clone()));
        let a = ledger.fleet.stats.entry("a".into()).or_default();
        a.fail("copy", t);
        a.success("poster", t);
        // A is impaired only for copy, B is impaired only for poster.
        ledger
            .fleet
            .stats
            .entry("b".into())
            .or_default()
            .fail("poster", t);
        assert_eq!(pool.pick(&ledger, "a", &copy), None);
        assert_eq!(pool.pick(&ledger, "b", &poster), None);
        assert_eq!(pool.pick(&ledger, "a", &both), Some(0));
        assert_eq!(pool.pick(&ledger, "b", &both), Some(1));
        ledger.fleet.tasks[0].node = "a".into();
        ledger.fleet.tasks[0].transition("running", "制作中");
        assert_eq!(pool.pick(&ledger, "a", &both), None);
    }

    #[test]
    fn versatile_node_takes_the_only_job_its_peer_cannot_do() {
        let mut fleet = Fleet::default();
        let mut ledger = Ledger::default();
        for (key, creative) in [("first", ""), ("second", "video")] {
            let plan = serde_json::from_value(json!({
                "request_id":key,"title":"新品","product":"手表","price_cents":900,
                "cost_cents":200,"margin_pct":10,"stock":50,"platforms":["微博"],
                "node_copy":creative.is_empty(),"creative":creative
            }))
            .unwrap();
            ledger.create(plan, "", &[], "").unwrap();
        }
        let both = vec!["copy".to_owned(), "video".to_owned()];
        let copy = vec!["copy".to_owned()];
        for (n, caps) in [("studio", both.clone()), ("office", copy.clone())] {
            fleet.grants.insert(
                n.into(),
                Grant {
                    delivery_lock: Default::default(),
                    digest: pairing::fingerprint(&id()),
                    caps: caps.clone(),
                    daily_limit: None,
                },
            );
            fleet.live.lock().unwrap().insert(
                n.into(),
                Presence {
                    at: now(),
                    caps,
                    ..Default::default()
                },
            );
        }
        assert_eq!(fleet.pick(&ledger, "studio", &both), Some(1));
        assert_eq!(fleet.pick(&ledger, "office", &copy), Some(0));
        ledger
            .fleet
            .stats
            .entry("office".into())
            .or_default()
            .disabled = true;
        assert_eq!(fleet.pick(&ledger, "studio", &both), Some(0));
    }

    #[test]
    fn quarantined_tool_does_not_hold_up_fallback_on_a_healthy_machine() {
        let pool = Fleet::default();
        let mut ledger = Ledger::default();
        let plan =
            serde_json::from_value(json!({"title":"新品","product":"手表","price_cents":900,
            "cost_cents":200,"margin_pct":10,"stock":50,"platforms":["微博"],
            "node_copy":true,"creative":"poster","request_id":"example"}))
            .unwrap();
        ledger.create(plan, "", &[], "").unwrap();
        let t = now();
        let score = ledger.fleet.stats.entry("a".into()).or_default();
        for i in 0..5 {
            score.fail("copy", t - 300 + i * 60);
            score.success("poster", t - 300 + i * 60);
        }
        assert!(score.tool("copy").disabled);
        assert_eq!(score.tool("poster").accepted, 5);
        for delta in [0, 180] {
            pool.live.lock().unwrap().insert(
                "a".into(),
                Presence {
                    caps: vec!["poster".into(), "copy".into()],
                    at: t + delta,
                    ..Default::default()
                },
            );
            let expected = if delta == 0 { vec![] } else { vec![1] };
            assert_eq!(pool.stalled(&ledger, t + delta), expected);
        }
    }

    #[test]
    fn quarantine_repeated_failures_and_reset_quota_at_midnight() {
        let mut ledger = Ledger::default();
        for _ in 0..5 {
            let mut w = Work::new("g", "copy", "j", "");
            w.node = "test".into();
            ledger.fleet.tasks.push(w);
            let i = ledger.fleet.tasks.len() - 1;
            failure(&mut ledger, i, "error");
        }
        let score = ledger.fleet.stats.get_mut("test").unwrap();
        assert!(!score.disabled);
        assert!(score.tools["copy"].disabled);
        assert!(!score.tool("video").disabled);
        score.charge(86399);
        assert!(score.spent(86399, Some(1)));
        assert!(!score.spent(86400, Some(1)));
        assert!(!score.spent(86399, None));
        score.charge(86400);
        assert_eq!(score.today(86400), 1);
    }
    #[test]
    fn only_expire_continuous_unavailability_of_ready_tasks() {
        let pool = Fleet::default();
        let mut l = Ledger::default();
        let plan=serde_json::from_value(json!({"title":"推荐","product":"手表","price_cents":900,"cost_cents":200,"margin_pct":10,"stock":50,"platforms":["微博"],"node_copy":true,"creative":"ai_video","request_id":"example"})).unwrap();
        l.create(plan, "", &[], "").unwrap();
        let start = now();
        assert!(pool.stalled(&l, start).is_empty());
        // The video is still waiting for its AI background.
        assert_eq!(pool.stalled(&l, start + 180), vec![0, 2]);
        l.paused = true;
        assert!(pool.stalled(&l, start + 190).is_empty());
        l.paused = false;
        assert!(pool.stalled(&l, start + 999).is_empty());
        pool.live.lock().unwrap().insert(
            "writer".into(),
            Presence {
                at: start + 1179,
                caps: vec!["copy".into()],
                ..Default::default()
            },
        );
        assert_eq!(pool.stalled(&l, start + 1179), vec![0]);
        l.goals[0].paused = true;
        assert!(pool.stalled(&l, start + 1180).is_empty());
        l.goals[0].paused = false;
        assert!(pool.stalled(&l, start + 2000).is_empty());
    }
}
