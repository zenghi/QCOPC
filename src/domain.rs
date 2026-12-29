//! All money is in integer fen. Decision logic never consults a language model.
use crate::content::{Draft, PLATFORMS};
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

pub type Validation<T> = Result<T, String>;
pub fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}
pub fn id() -> String {
    Uuid::new_v4().to_string()
}
pub fn money(c: i64) -> String {
    format!("¥{}.{:02}", c / 100, c % 100)
}
fn check(ok: bool, msg: &str) -> Validation<()> {
    if ok {
        Ok(())
    } else {
        Err(msg.into())
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Plan {
    pub title: String,
    pub product: String,
    #[serde(default)]
    pub selling_points: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub campaign_brief: String,
    #[serde(default)]
    pub audience: String,
    pub price_cents: i64,
    pub cost_cents: i64,
    pub stock: i64,
    #[serde(default)]
    pub reserved: i64,
    #[serde(default)]
    pub qty: i64,
    #[serde(default)]
    pub offer_cents: i64,
    pub margin_pct: i64,
    #[serde(default)]
    pub budget_cents: i64,
    pub platforms: Vec<String>,
    #[serde(default)]
    pub start_at: i64,
    #[serde(default)]
    pub interval_min: i64,
    #[serde(default)]
    pub auto_publish: bool,
    // Omission preserves open-ended legacy campaigns. Reject explicit null
    // rather than silently granting an open-ended window.
    #[serde(
        default,
        deserialize_with = "explicit",
        skip_serializing_if = "Option::is_none"
    )]
    pub publish_until: Option<i64>,
    // Older clients grant all selected channels. Only a missing field can
    // select that legacy behavior: null must never widen a narrower grant.
    #[serde(
        default,
        deserialize_with = "explicit",
        skip_serializing_if = "Option::is_none"
    )]
    pub publish_platforms: Option<Vec<String>>,
    #[serde(default)]
    pub publish_target: String,
    #[serde(default)]
    pub use_models: bool,
    #[serde(default)]
    pub node_copy: bool,
    #[serde(default)]
    pub creative: String,
    #[serde(default)]
    pub source_id: String,
    #[serde(default)]
    pub request_id: String,
}

fn explicit<'de, D: serde::Deserializer<'de>, T: Deserialize<'de>>(
    input: D,
) -> Result<Option<T>, D::Error> {
    T::deserialize(input).map(Some)
}

impl Plan {
    fn publish_channels(&self) -> &[String] {
        if self.auto_publish {
            self.publish_platforms.as_deref().unwrap_or(&self.platforms)
        } else {
            &[]
        }
    }

    pub(crate) fn publishes_to(&self, platform: &str) -> bool {
        self.publish_channels().iter().any(|p| p == platform)
    }

    fn slot_time(&self, created_at: i64, slot: i64) -> i64 {
        self.start_at.max(created_at) + slot * 60 * self.interval_min
    }

    fn validate_channels(&self, allowed: &[String]) -> Validation<()> {
        check(
            !self.platforms.is_empty() && self.platforms.len() <= PLATFORMS.len(),
            "请选择有效平台",
        )?;
        for (i, p) in self.platforms.iter().enumerate() {
            check(
                (if allowed == [crate::content::SIM_BLOG] {
                    p == crate::content::SIM_BLOG
                } else {
                    PLATFORMS.contains(&p.as_str())
                }) && !self.platforms[..i].contains(p),
                "平台未支持或重复",
            )?;
        }
        if !self.auto_publish {
            return check(
                self.publish_platforms.is_none(),
                "仅实发目标可以指定发布渠道",
            );
        }
        let channels = self.publish_channels();
        check(!channels.is_empty(), "请至少授权一个发布渠道")?;
        // Consume in order. A duplicate, foreign or reordered channel cannot
        // silently change the schedule the owner confirmed.
        let mut selected = self.platforms.iter();
        for channel in channels {
            check(
                selected.any(|p| p == channel),
                "实发渠道须在所选平台内，按原顺序且不能重复",
            )?;
            check(allowed.contains(channel), "该平台未获得自动发布授权")?;
            check(
                self.creative.is_empty() || matches!(channel.as_str(), "Telegram" | "Mastodon"),
                "带素材实发仅支持已授权的 Telegram 和 Mastodon",
            )?;
        }
        Ok(())
    }

    pub(crate) fn safe_input(&self) -> bool {
        // Also check material which a particular template might omit.
        let d = Draft {
            title: self.product.clone(),
            body: [
                "商品资料",
                &self.selling_points,
                &self.audience,
                &self.campaign_brief,
            ]
            .into_iter()
            .filter(|s| !s.trim().is_empty())
            .collect::<Vec<_>>()
            .join(" "),
            asset: "素材".into(),
            kind: "资料".into(),
        };
        crate::content::inspect("微信公众号", &d).is_empty()
            && crate::content::inspect_price(&d, self.price_cents).is_empty()
    }

    pub fn validate(&self, models: bool, allowed: &[String]) -> Validation<()> {
        for (v, n, required) in [
            (&self.title, 100, true),
            (&self.product, 80, true),
            (&self.selling_points, 1000, false),
            (&self.campaign_brief, 200, false),
            (&self.audience, 150, false),
        ] {
            check(
                (!required || !v.trim().is_empty())
                    && v.chars().count() <= n
                    && !v.chars().any(|c| c.is_control() && c != '\n'),
                "商品、目标或描述为空、过长或含控制字符",
            )?;
        }
        check(
            !self.product.contains('\n') && !self.title.contains('\n'),
            "名称请使用单行",
        )?;
        check(
            (1..=100_000_000).contains(&self.price_cents)
                && (0..=100_000_000).contains(&self.cost_cents)
                && (0..=100_000_000).contains(&self.offer_cents),
            "单价或成本超出范围",
        )?;
        check(
            (0..=1_000_000).contains(&self.stock)
                && (0..=self.stock).contains(&self.reserved)
                && (0..=1_000_000).contains(&self.qty),
            "请检查库存、预留量与需求量",
        )?;
        check(
            (0..=90).contains(&self.margin_pct)
                && (0..=100_000_000_000).contains(&self.budget_cents),
            "请检查毛利率与预算",
        )?;
        check(
            (0..=4_102_444_800).contains(&self.start_at)
                && (0..=10080).contains(&self.interval_min),
            "排期超出范围",
        )?;
        check(self.request_id.len() <= 128, "请求标识过长")?;
        self.validate_channels(allowed)?;
        check(!self.use_models || models, "尚未配置外部模型")?;
        if self.auto_publish {
            check(
                self.price_cents >= self.floor(),
                "标价低于毛利底线，不可自动发布",
            )?;
            check(self.available() > 0, "当前无可用库存，不可自动发布")?;
        }
        Ok(())
    }
    pub fn floor(&self) -> i64 {
        let factor = 100 - self.margin_pct;
        (self.cost_cents * 100 + factor - 1) / factor
    }
    pub fn quote(&self) -> i64 {
        self.floor().max(if self.offer_cents == 0 {
            self.price_cents
        } else {
            self.offer_cents
        })
    }
    pub fn available(&self) -> i64 {
        self.stock - self.reserved
    }
    pub fn shortage(&self) -> i64 {
        (self.qty - self.available()).max(0)
    }
    pub fn inventory_text(&self) -> String {
        if self.auto_publish && self.available() == 0 && self.qty == 0 {
            return "暂无可用库存，请补货后再发布".into();
        }
        if self.shortage() > 0 {
            format!(
                "可用 {} 件，缺 {} 件。先核实在途采购，再承诺交期。",
                self.available(),
                self.shortage()
            )
        } else {
            format!(
                "库存 {} 件，预留 {} 件，可用 {} 件。",
                self.stock,
                self.reserved,
                self.available()
            )
        }
    }
    pub fn quote_text(&self) -> String {
        let mut text = format!("毛利底价 {}，", money(self.floor()));
        if self.qty > 0 {
            text += &format!(
                "建议报 {} × {} 件，合计 {}。",
                money(self.quote()),
                self.qty,
                money(self.quote() * self.qty)
            );
            if self.shortage() > 0 {
                text += "库存不足，暂不确认交付。";
            }
        } else if self.price_cents < self.floor() {
            text += "当前标价过低，建议调价。";
        } else {
            text += "标价达到毛利底线。";
        }
        text
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Goal {
    pub id: String,
    pub created_at: i64,
    #[serde(flatten)]
    pub plan: Plan,
    // Once the host observes expiry, even a clock correction cannot restore
    // consent. Keep mutable state out of Plan for create-command replays.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub publish_expired: bool,
    pub paused: bool,
    pub order: Option<Order>,
    // Preserve the original inputs for create-command idempotency after a stock refresh.
    #[serde(default)]
    pub initial_stock: Option<(i64, i64)>,
    #[serde(default)]
    pub model_profile: String,
}
impl Goal {
    pub(crate) fn expired_at(&self, t: i64) -> bool {
        self.publish_expired || self.plan.publish_until.is_some_and(|end| t >= end)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Order {
    pub unit_cents: i64,
    pub total_cents: i64,
    pub paid_cents: i64,
    pub shipped: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OrderAction {
    pub action: String,
    #[serde(default)]
    pub amount_cents: i64,
    #[serde(default)]
    pub request_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Kind {
    Inventory,
    Quote,
    Content,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    Queued,
    Running,
    Review,
    Scheduled,
    Publishing,
    Ready,
    Done,
    Published,
    Blocked,
    Unknown,
}
/// Only persisted for an unresolved, explicitly simulated publication.
/// Old or production jobs without a sent record are never probed.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct SimReceiptCheck {
    pub sha256: String,
    pub sent_at: i64,
    pub expires: i64,
    pub retry_at: i64,
    pub attempts: u8,
    #[serde(default)]
    pub throttled: bool,
}

/// A terminal check has no request digest and can never be claimed again.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(crate) enum SimReceiptResult {
    Recovered,
    Conflict(u8),
    Unavailable,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Job {
    pub id: String,
    pub goal_id: String,
    pub kind: Kind,
    pub platform: String,
    pub status: Status,
    pub attempts: u32,
    pub worker: String,
    pub model: String,
    pub detail: String,
    pub draft: Option<Draft>,
    pub due_at: i64,
    pub receipt: String,
    pub updated_at: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sim_check: Option<SimReceiptCheck>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sim_published_at: Option<i64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sim_result: Option<SimReceiptResult>,
    // Lower bound for internal reviews after the request digest is discarded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) sim_sent_at: Option<i64>,
    // Lease keys never enter the owner-facing JSON.
    pub lease: String,
    pub expires: i64,
}
impl Job {
    pub fn new(goal: &Goal, kind: Kind, platform: &str, slot: i64) -> Self {
        Self {
            id: id(),
            goal_id: goal.id.clone(),
            kind,
            platform: platform.into(),
            status: Status::Queued,
            attempts: 0,
            worker: String::new(),
            model: String::new(),
            detail: "等待调度".into(),
            draft: None,
            due_at: goal.plan.slot_time(goal.created_at, slot),
            receipt: String::new(),
            updated_at: goal.created_at,
            sim_check: None,
            sim_published_at: None,
            sim_result: None,
            sim_sent_at: None,
            lease: String::new(),
            expires: 0,
        }
    }
    pub fn transition(&mut self, status: Status, detail: impl Into<String>) {
        self.updated_at = now();
        self.status = status;
        self.detail = detail.into();
        self.expires = 0;
        self.lease.clear();
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Event {
    pub at: i64,
    pub goal_id: String,
    pub message: String,
    pub level: String,
}
#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct Ledger {
    #[serde(default)]
    pub fleet: crate::fleet::Pool,
    #[serde(default)]
    pub erp: crate::erp::Erp,
    #[serde(default)]
    pub assignments: Vec<crate::assignments::Assignment>,
    pub paused: bool,
    pub goals: Vec<Goal>,
    pub jobs: Vec<Job>,
    pub events: Vec<Event>,
    pub receipts: Vec<(String, OrderAction)>,
}
impl Ledger {
    pub fn log(&mut self, g: &str, message: impl Into<String>, level: &str) {
        self.events.insert(
            0,
            Event {
                at: now(),
                goal_id: g.into(),
                message: message.into(),
                level: level.into(),
            },
        );
        self.events.truncate(500);
    }
    pub fn create(
        &mut self,
        mut plan: Plan,
        model_profile: &str,
        allowed: &[String],
        target: &str,
    ) -> Validation<()> {
        plan.title = plan.title.trim().to_string();
        plan.product = plan.product.trim().to_string();
        if !plan.request_id.is_empty() {
            if let Some(g) = self
                .goals
                .iter()
                .find(|g| g.plan.request_id == plan.request_id)
            {
                let mut initial = g.plan.clone();
                if let Some((stock, reserved)) = g.initial_stock {
                    initial.stock = stock;
                    initial.reserved = reserved;
                }
                return check(initial == plan, "同一请求标识对应不同的方案");
            }
        }
        plan.validate(!model_profile.is_empty(), allowed)?;
        let created_at = now();
        if let Some(end) = plan.publish_until {
            check(plan.auto_publish, "仅自动发布目标可以设置实发截止时间")?;
            // validate_channels guaranteed a nonempty list of live slots.
            let last = plan.publish_channels().len() as i64 - 1;
            check(
                end > plan.slot_time(created_at, last) && end <= 4_102_444_800,
                "实发截止时间须晚于当前时间和最后一条实发排期，且不晚于 2100 年初",
            )?;
        }
        if plan.auto_publish {
            check(
                !target.is_empty() && plan.publish_target == target,
                "发布账号配置已变更，请重新核对目标",
            )?;
            check(
                plan.safe_input(),
                "商品资料未通过公开内容检查，无法授权自动发布",
            )?;
        } else {
            check(plan.publish_target.is_empty(), "仅实发目标需要发布账号")?;
        }
        check(
            !plan.auto_publish || !plan.request_id.trim().is_empty(),
            "自动发布必须携带唯一请求标识",
        )?;

        let goal = Goal {
            id: id(),
            created_at,
            publish_expired: false,
            initial_stock: Some((plan.stock, plan.reserved)),
            model_profile: if plan.use_models {
                model_profile.into()
            } else {
                String::new()
            },
            plan,
            paused: false,
            order: None,
        };
        self.jobs.push(Job::new(&goal, Kind::Inventory, "", 0));
        self.jobs.push(Job::new(&goal, Kind::Quote, "", 0));
        let mut slot = 0;
        for p in &goal.plan.platforms {
            // All-draft goals retain their suggested calendar. In a mixed
            // goal, only approved destinations consume publication slots.
            let mut job = Job::new(&goal, Kind::Content, p, slot);
            if goal.plan.auto_publish && !goal.plan.publishes_to(p) {
                job.due_at = 0;
            } else {
                slot += 1;
            }
            self.jobs.push(job);
        }
        self.log(
            &goal.id,
            format!(
                "{} · 已派发库存核对、报价和 {} 个渠道任务",
                goal.plan.title,
                goal.plan.platforms.len()
            ),
            "info",
        );
        self.fleet.enqueue(&goal.id, &goal.plan, &self.jobs);
        self.goals.insert(0, goal);
        Ok(())
    }
    pub fn stock(&mut self, gid: &str, stock: i64, reserved: i64) -> Validation<()> {
        let g = self
            .goals
            .iter_mut()
            .find(|g| g.id == gid)
            .ok_or("目标不存在")?;
        check(g.order.is_none(), "已有订单，不可改变原报价的库存记录")?;
        check(
            (0..=1_000_000).contains(&stock) && (0..=stock).contains(&reserved),
            "库存或预留量无效",
        )?;
        check(
            !self
                .jobs
                .iter()
                .any(|j| j.goal_id == gid && j.status == Status::Publishing),
            "正在提交发布，请稍后刷新库存",
        )?;
        if (g.plan.stock, g.plan.reserved) == (stock, reserved) {
            return Ok(());
        }
        g.initial_stock
            .get_or_insert((g.plan.stock, g.plan.reserved));
        g.plan.stock = stock;
        g.plan.reserved = reserved;
        for j in self.jobs.iter_mut().filter(|j| j.goal_id == gid) {
            if j.kind != Kind::Content {
                j.transition(Status::Queued, "库存变更，等待复核")
            } else if j.status == Status::Scheduled {
                j.transition(Status::Review, "库存变更，复核后按原计划处理")
            }
        }
        self.log(gid, "已更新库存，自动重新核算报价和交付能力", "info");
        Ok(())
    }
    pub fn order(&mut self, gid: &str, action: OrderAction) -> Validation<()> {
        check(action.request_id.len() <= 128, "请求标识过长")?;
        if !action.request_id.is_empty() {
            if let Some((_, old)) = self
                .receipts
                .iter()
                .find(|(g, a)| g == gid && a.request_id == action.request_id)
            {
                return check(*old == action, "相同请求标识对应不同操作");
            }
        }
        let g = self
            .goals
            .iter_mut()
            .find(|g| g.id == gid)
            .ok_or("未找到目标")?;
        let message = match action.action.as_str() {
            "confirm" => {
                check(g.order.is_none(), "本目标已有订单")?;
                let p = &g.plan;
                check(p.qty > 0 && p.shortage() == 0, "请先确认需求与库存")?;
                check(
                    [Kind::Inventory, Kind::Quote].iter().all(|kind| {
                        self.jobs.iter().any(|j| {
                            j.goal_id == gid && &j.kind == kind && j.status == Status::Done
                        })
                    }),
                    "报价和库存尚未核对完成",
                )?;
                let total = p.quote() * p.qty;
                g.order = Some(Order {
                    unit_cents: p.quote(),
                    total_cents: total,
                    paid_cents: 0,
                    shipped: false,
                });
                format!("已登记本地订单，合计 {}", money(total))
            }
            "collect" => {
                let o = g.order.as_mut().ok_or("请先创建订单")?;
                check(!action.request_id.is_empty(), "登记回款必须带唯一请求标识")?;
                check(
                    action.amount_cents > 0 && action.amount_cents <= o.total_cents - o.paid_cents,
                    "回款金额应大于零且不超过待收款",
                )?;
                o.paid_cents += action.amount_cents;
                format!(
                    "已登记回款 {}，剩余 {}",
                    money(action.amount_cents),
                    money(o.total_cents - o.paid_cents)
                )
            }
            "ship" => {
                let o = g.order.as_mut().ok_or("请先创建订单")?;
                check(!o.shipped, "已登记发货")?;
                o.shipped = true;
                "已登记发货".into()
            }
            _ => return Err("订单操作无效".into()),
        };
        if !action.request_id.is_empty() {
            self.receipts.push((gid.into(), action));
        }
        self.log(gid, message, "ok");
        Ok(())
    }
}
