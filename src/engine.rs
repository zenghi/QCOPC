//! Every task has a durable owner, a bounded lease and a next action. Local
//! reviews are separate from drafting; publication is never a retryable stage.
use crate::{
    connectors::Connectors,
    content::{self, Draft},
    domain::*,
    store::Store,
};
use serde::Deserialize;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone)]
pub struct Engine {
    pub store: Arc<Store>,
    pub bridges: Connectors,
    pub fleet: crate::fleet::Fleet,
    pub allowed: Vec<String>,
    pub target: String,
    pub model_profile: String,
    workers: Arc<Mutex<BTreeMap<String, i64>>>,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Completion {
    pub id: String,
    pub name: String,
    pub lease: String,
    pub draft: Draft,
}

enum Dispatch {
    Idle,
    Handled,
    Execute(Box<(Job, Plan)>),
}

const LOCAL: &str = "本机";
const SLOTS: usize = 4;
const WORKER_LEASE: i64 = 30;
const ONLINE: i64 = 10;

fn active(l: &Ledger, j: &Job) -> bool {
    !l.paused && l.goals.iter().any(|g| g.id == j.goal_id && !g.paused)
}
fn public_input(p: &Plan, j: &Job) -> Value {
    let mut data = json!({"product":p.product,"selling_points":p.selling_points,"audience":p.audience,"price_cents":p.price_cents,"platform":j.platform});
    if p.use_models && !p.campaign_brief.is_empty() {
        data["campaign_brief"] = json!(p.campaign_brief);
    }
    data
}
fn local_draft(p: &Plan, platform: &str) -> Draft {
    content::generate(
        platform,
        &p.product,
        &p.selling_points,
        &p.audience,
        p.price_cents,
    )
}

impl Engine {
    pub fn new(store: Store, bridges: Connectors, allowed: Vec<String>, target: String) -> Self {
        let allowed = if bridges.can_publish() {
            allowed
        } else {
            vec![]
        };
        Self {
            store: Arc::new(store),
            model_profile: bridges.model_profile(),
            bridges,
            fleet: Default::default(),
            allowed,
            target,
            workers: Default::default(),
        }
    }
    pub fn snapshot(&self) -> Value {
        let t = now();
        let workers = self
            .workers
            .lock()
            .unwrap()
            .iter()
            .map(|(k, last)| {
                json!({
                    "name":k,"online":t-*last<=ONLINE,"last_seen":last,"capabilities":["content"]
                })
            })
            .collect::<Vec<_>>();
        self.store.read(|l|{
            let mut jobs=serde_json::to_value(&l.jobs).expect("serialize jobs");
            for j in jobs.as_array_mut().unwrap(){
                let map=j.as_object_mut().unwrap();map.remove("lease");map.remove("expires");
            }
            json!({"paused":l.paused,"platforms":content::PLATFORMS,"models":self.bridges.labels(),
                "publishable":self.allowed,"publish_target":self.target,"publish_scopes":self.bridges.scopes,"workers":workers,"inbox":crate::inbox::enabled(),"fleet":self.fleet.snapshot(l),"erp":crate::erp::snapshot(l),"assignments":l.assignments,"goals":l.goals,"jobs":jobs,"events":l.events})
        })
    }
    pub fn claim(&self, name: &str) -> Validation<Value> {
        let t = now();
        if name.is_empty()
            || name.chars().count() > 48
            || name == LOCAL
            || !name
                .chars()
                .all(|c| c.is_alphanumeric() || "._-".contains(c))
        {
            return Err("节点名称无效".into());
        }
        {
            let mut workers = self.workers.lock().unwrap();
            workers.retain(|_, ts| t - *ts < 86400);
            if workers.len() >= 128 && !workers.contains_key(name) {
                return Err("节点数量已达上限".into());
            }
            workers.insert(name.into(), t);
        }
        let next = |l: &Ledger| {
            if l.jobs
                .iter()
                .any(|j| j.status == Status::Running && j.worker == name)
            {
                return None;
            }
            l.jobs.iter().position(|j| {
                j.status == Status::Queued
                    && j.kind == Kind::Content
                    && j.attempts == 0
                    && active(l, j)
                    && l.goals.iter().any(|g| {
                        g.id == j.goal_id
                            && !g.plan.use_models
                            && !g.plan.node_copy
                            && g.plan.safe_input()
                    })
            })
        };
        if !self.store.read(|l| next(l).is_some()) {
            return Ok(json!({"task":null}));
        }
        self.store.change(|l| {
            let Some(i) = next(l) else {
                return Ok(json!({"task":null}));
            };
            let j = &mut l.jobs[i];
            let p = &l.goals.iter().find(|g| g.id == j.goal_id).unwrap().plan;
            j.transition(Status::Running, "远程节点生成中");
            j.lease = id();
            j.expires = t + WORKER_LEASE;
            j.worker = name.to_owned();
            j.attempts += 1;
            let mut v = public_input(p, j);
            v["id"] = json!(j.id);
            v["lease"] = json!(j.lease);
            Ok(json!({"task":v}))
        })
    }
    pub fn complete(&self, data: Completion) -> Validation<()> {
        self.store.change(|l| {
            let j = l
                .jobs
                .iter_mut()
                .find(|j| j.id == data.id)
                .ok_or("任务不存在")?;
            if j.status != Status::Running
                || j.worker == LOCAL
                || j.lease != data.lease
                || j.worker != data.name
                || j.expires <= now()
            {
                return Err("执行权已过期或无效".into());
            }
            let p = &l.goals.iter().find(|g| g.id == j.goal_id).unwrap().plan;
            // Workers run deterministic templates only. Recompute on the trusted
            // side to keep an old client or a leaked token from publishing arbitrary text.
            if data.draft != local_draft(p, &j.platform) {
                j.transition(Status::Queued, "节点结果与当前模板不符，切回本机");
                let gid = j.goal_id.clone();
                l.log(&gid, "工作节点结果不一致，已切回本机", "warn");
            } else {
                j.draft = Some(data.draft);
                j.model = "远程模板".into();
                j.transition(Status::Review, "远程结果待验收");
            }
            Ok(())
        })
    }
    pub fn edit(&self, id: &str, draft: Draft) -> Validation<()> {
        self.store.change(|l| {
            let j = l.jobs.iter_mut().find(|j| j.id == id).ok_or("未找到任务")?;
            if j.kind != Kind::Content || !matches!(j.status, Status::Ready | Status::Blocked) {
                return Err("当前任务不能修改".into());
            }
            j.draft = Some(draft);
            j.model = "手动编辑".into();
            j.transition(Status::Review, "已更新，等待重新验收");
            let gid = j.goal_id.clone();
            l.log(&gid, "已提交修订，等待复验", "info");
            Ok(())
        })
    }
    pub fn resolve(&self, id: &str, receipt: &str) -> Validation<()> {
        if receipt.trim().is_empty() || receipt.len() > 256 || receipt.chars().any(char::is_control)
        {
            return Err("请提供有效的已发布回执".into());
        }
        self.store.change(|l| {
            if l.jobs.iter().any(|j| j.receipt == receipt.trim()) {
                return Err("回执已使用".into());
            }
            let j = l
                .jobs
                .iter_mut()
                .find(|j| j.id == id && j.status == Status::Unknown)
                .ok_or("任务并非待核实状态")?;
            j.receipt = receipt.trim().into();
            j.transition(Status::Published, "已由负责人核对平台回执");
            let gid = j.goal_id.clone();
            l.log(&gid, "已人工核实发布回执，未重新发送", "ok");
            Ok(())
        })
    }
    /// Run before the listener starts, as well as for expired leases in service.
    pub fn recover(&self, startup: bool) -> Validation<()> {
        let expired = |j: &Job| {
            matches!(j.status, Status::Running | Status::Publishing)
                && (startup || j.expires <= now())
        };
        if !self.store.read(|l| l.jobs.iter().any(expired)) {
            return Ok(());
        }
        self.store.change(|l| {
            let mut notes = Vec::new();
            for j in l.jobs.iter_mut().filter(|j| expired(j)) {
                if j.status == Status::Publishing {
                    j.transition(Status::Unknown, "未收到明确回执，请核实，禁止自动重发")
                } else if j.attempts >= 3 {
                    j.transition(Status::Blocked, "任务多次未完成，已停止重试")
                } else {
                    j.transition(Status::Queued, "执行中断，已安排本机接续")
                }
                notes.push((j.goal_id.clone(), format!("{} · {}", j.platform, j.detail)));
            }
            for (gid, n) in notes {
                l.log(&gid, n, "warn")
            }
            Ok(())
        })
    }
    fn pick(&self, l: &Ledger, wait_for_peer: bool) -> Option<usize> {
        if l.paused {
            return None;
        }
        let t = now();
        l.jobs
            .iter()
            .enumerate()
            .filter_map(|(i, j)| {
                if !matches!(
                    j.status,
                    Status::Queued | Status::Review | Status::Scheduled
                ) || !active(l, j)
                {
                    return None;
                }
                let priority = match j.status {
                    Status::Review => 0,
                    Status::Scheduled
                        if j.due_at <= t
                            && l.goals.iter().any(|g| {
                                g.id == j.goal_id && l.fleet.media_ready(&g.id, &g.plan)
                            })
                            && l.jobs.iter().any(|item| {
                                item.goal_id == j.goal_id
                                    && item.kind == Kind::Inventory
                                    && item.status == Status::Done
                            }) =>
                    {
                        1
                    }
                    Status::Queued if j.kind != Kind::Content => 2,
                    Status::Queued if l.fleet.pending_copy(&j.id) => return None,
                    Status::Queued => {
                        if wait_for_peer
                            && j.attempts == 0
                            && t - j.updated_at < 3
                            && l.goals
                                .iter()
                                .any(|g| g.id == j.goal_id && !g.plan.use_models)
                        {
                            return None;
                        }
                        3
                    }
                    _ => return None,
                };
                Some((priority, j.updated_at, i))
            })
            .min()
            .map(|(_, _, i)| i)
    }
    fn next(&self) -> Validation<Dispatch> {
        let t = now();
        let wait = self
            .workers
            .lock()
            .unwrap()
            .values()
            .any(|ts| t - *ts <= ONLINE);
        if !self.store.read(|l| self.pick(l, wait).is_some()) {
            return Ok(Dispatch::Idle);
        }
        self.store.change(|l| {
            let Some(i) = self.pick(l, wait) else {
                return Ok(Dispatch::Idle);
            };
            let j = &mut l.jobs[i];
            let p = l
                .goals
                .iter()
                .find(|g| g.id == j.goal_id)
                .unwrap()
                .plan
                .clone();
            match j.status {
                Status::Review => review(j, &p),
                Status::Scheduled => {
                    if !p.publishes_to(&j.platform) || !self.allowed.contains(&j.platform) {
                        j.transition(Status::Ready, "渠道未启用，保留草稿");
                    } else if self.target.is_empty() || p.publish_target != self.target {
                        j.transition(
                            Status::Ready,
                            "发布账号或接口已变化，保留草稿。如需发布请重新创建目标",
                        );
                    } else if !p.safe_input()
                        || !j
                            .draft
                            .as_ref()
                            .is_some_and(|d| check_draft(&j.platform, d, &p).is_empty())
                    {
                        j.transition(
                            Status::Blocked,
                            "待发布内容或商品资料未通过复验，已停止发送",
                        );
                    } else {
                        j.transition(Status::Publishing, "已提交发布请求，等待回执");
                        j.expires = t + 60;
                        j.lease = id();
                    }
                }
                _ => {
                    j.attempts += 1;
                    j.worker = LOCAL.into();
                    match j.kind {
                        Kind::Inventory => j.transition(
                            if p.shortage() > 0 || (p.auto_publish && p.available() == 0) {
                                Status::Blocked
                            } else {
                                Status::Done
                            },
                            p.inventory_text(),
                        ),
                        Kind::Quote => j.transition(Status::Done, p.quote_text()),
                        Kind::Content => {
                            j.transition(Status::Running, "正在生成渠道内容");
                            j.expires = t + 120;
                            j.lease = id();
                        }
                    }
                }
            }
            if matches!(j.status, Status::Running | Status::Publishing) {
                return Ok(Dispatch::Execute(Box::new((j.clone(), p))));
            }
            let event = format!(
                "{} · {}",
                if j.platform.is_empty() {
                    &p.product
                } else {
                    &j.platform
                },
                j.detail
            );
            let gid = j.goal_id.clone();
            let level = if j.status == Status::Blocked {
                "warn"
            } else {
                "ok"
            };
            l.log(&gid, event, level);
            // A synchronous decision consumed this slot, no outbound operation.
            Ok(Dispatch::Handled)
        })
    }
    async fn execute(&self, job: Job, p: Plan) -> Validation<()> {
        let permitted = self.store.read(|l| {
            l.jobs
                .iter()
                .any(|j| j.id == job.id && j.lease == job.lease && active(l, j))
        });
        if !permitted {
            return self.store.change(|l| {
                if let Some(j) = l
                    .jobs
                    .iter_mut()
                    .find(|j| j.id == job.id && j.lease == job.lease)
                {
                    j.transition(
                        if job.status == Status::Publishing {
                            Status::Scheduled
                        } else {
                            Status::Queued
                        },
                        "调度已暂停",
                    );
                }
                Ok(())
            });
        }
        if job.status == Status::Publishing {
            let mut payload = json!({"job_id":job.id,"platform":job.platform,"product":p.product,"draft":job.draft});
            if !p.creative.is_empty() {
                match self.publish_media(&job.goal_id) {
                    Ok(v) => payload["media"] = v,
                    Err(message) => {
                        return self.store.change(|l| {
                            let j = owned(l, &job)?;
                            j.transition(Status::Scheduled, "素材校验失败，等待重新制作");
                            l.fleet.block_output(&job.goal_id, &message);
                            l.log(&job.goal_id, message, "warn");
                            Ok(())
                        })
                    }
                }
            }
            let result = self.bridges.publish(&job.id, payload).await;
            return self.store.change(|l| {
                let duplicate = result
                    .as_ref()
                    .is_ok_and(|r| l.jobs.iter().any(|j| &j.receipt == r));
                let j = owned(l, &job)?;
                match result {
                    Ok(_) if duplicate => {
                        j.transition(Status::Unknown, "回执已用于其他任务，请核实，禁止自动重发")
                    }
                    Ok(r) => {
                        j.receipt = r;
                        j.transition(Status::Published, "发布桥已返回成功回执");
                    }
                    Err(e) => j.transition(Status::Unknown, e),
                }
                let msg = format!("{} · {}", job.platform, j.detail);
                let level = if j.status == Status::Published {
                    "ok"
                } else {
                    "warn"
                };
                l.log(&job.goal_id, msg, level);
                Ok(())
            });
        }
        let mut draft = local_draft(&p, &job.platform);
        let mut model = "本地模板".to_string();
        let approved = p.use_models
            && !self.model_profile.is_empty()
            && self.store.read(|l| {
                l.goals
                    .iter()
                    .any(|g| g.id == job.goal_id && g.model_profile == self.model_profile)
            });
        if p.use_models && !approved {
            model = "本地模板（模型配置已变化）".into();
        }
        if approved && p.safe_input() && content::inspect(&job.platform, &draft).is_empty() {
            let mut input = public_input(&p, &job);
            input["draft"] = json!(draft);
            if let Ok(Ok((result, label))) =
                tokio::time::timeout(Duration::from_secs(100), self.bridges.compose(input)).await
            {
                draft = result;
                model = label
            } else {
                model = "本地模板（模型不可用）".into()
            }
        }
        self.store.change(|l| {
            let j = owned(l, &job)?;
            j.model = model;
            j.draft = Some(draft);
            j.transition(Status::Review, "等待独立质检");
            Ok(())
        })
    }
    pub async fn run(self) {
        let mut ticker = tokio::time::interval(Duration::from_millis(350));
        ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        let mut tasks = tokio::task::JoinSet::new();
        loop {
            ticker.tick().await;
            while let Some(r) = tasks.try_join_next() {
                if let Err(e) = r {
                    eprintln!("agent stopped: {e}")
                }
            }
            if let Err(e) = self.recover_fleet(false).and_then(|_| self.recover(false)) {
                eprintln!("recovery: {e}");
                continue;
            }
            for _ in 0..SLOTS {
                if tasks.len() >= SLOTS {
                    break;
                }
                match self.next() {
                    Ok(Dispatch::Execute(task)) => {
                        let (job, p) = *task;
                        let owner = self.clone();
                        tasks.spawn(async move {
                            if let Err(e) = owner.execute(job, p).await {
                                eprintln!("task: {e}")
                            }
                        });
                    }
                    Ok(Dispatch::Handled) => {}
                    Ok(Dispatch::Idle) => break,
                    Err(e) => {
                        eprintln!("scheduler: {e}");
                        break;
                    }
                }
            }
        }
    }
}

fn owned<'a>(l: &'a mut Ledger, j: &Job) -> Validation<&'a mut Job> {
    l.jobs
        .iter_mut()
        .find(|x| x.id == j.id && x.status == j.status && x.lease == j.lease)
        .ok_or("任务已移交".into())
}

fn check_draft(platform: &str, draft: &Draft, p: &Plan) -> Vec<String> {
    let mut reasons = content::inspect(platform, draft);
    reasons.extend(content::inspect_price(draft, p.price_cents));
    reasons
}

fn review(job: &mut Job, p: &Plan) {
    let Some(d) = job.draft.as_ref() else {
        job.transition(Status::Blocked, "缺少产物");
        return;
    };
    let mut draft = d.clone();
    let mut note = String::new();
    let mut reasons = check_draft(&job.platform, &draft, p);
    if !reasons.is_empty() {
        let fixed = content::repair(&job.platform, &draft);
        if fixed != draft {
            draft = fixed;
            note = "已自动修复格式，".into();
            reasons = check_draft(&job.platform, &draft, p);
        }
    }
    if !reasons.is_empty() && p.use_models && job.model != "手动编辑" && p.safe_input() {
        let local = local_draft(p, &job.platform);
        if check_draft(&job.platform, &local, p).is_empty() {
            draft = local;
            reasons.clear();
            job.attempts += 1;
            note = "模型稿质检未通过，已用本地模板重写，".into();
            job.model = "本地模板（复验）".into();
        }
    }
    job.draft = Some(draft);
    if !reasons.is_empty() {
        job.transition(Status::Blocked, reasons.join(" · "))
    } else if p.publishes_to(&job.platform) {
        job.transition(
            Status::Scheduled,
            if p.shortage() > 0 || p.available() == 0 {
                "待补足库存后按原排期发布".to_string()
            } else {
                format!("{note}已验收，等待排期")
            },
        )
    } else if p.auto_publish {
        job.transition(Status::Ready, format!("{note}已验收，本渠道仅交付草稿"))
    } else {
        job.transition(Status::Ready, format!("{note}已验收，未发布"))
    }
}
