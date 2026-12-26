//! Text-only delegations. Each completed phase is a durable checkpoint.
//! Model responses are inert text, never interpreted as tools or commands.
use crate::{content::contains_private, domain::*, engine::Engine};
use serde::{Deserialize, Serialize};
use serde_json::json;
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Brief {
    pub request_id: String,
    pub kind: String,
    pub title: String,
    pub brief: String,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Stage {
    Planning,
    Writing,
    Reviewing,
    Revising,
    Done,
    Blocked,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Assignment {
    pub id: String,
    #[serde(flatten)]
    pub input: Brief,
    pub stage: Stage,
    pub paused: bool,
    pub attempts: u32,
    pub detail: String,
    pub plan: String,
    pub result: String,
    pub feedback: String,
    pub model: String,
    pub updated_at: i64,
    #[serde(default)]
    model_profile: String,
    revised: bool,
    expires: i64,
    interrupted: u8,
    checkpoint: Stage,
}

impl Assignment {
    fn ready(&self) -> bool {
        !self.paused && self.expires == 0 && !matches!(self.stage, Stage::Done | Stage::Blocked)
    }

    fn enter(&mut self, stage: Stage, message: impl Into<String>) {
        self.stage = stage;
        self.detail = message.into();
        self.updated_at = now();
        self.expires = 0;
    }

    fn finish(&mut self, response: Result<(String, String), String>) {
        self.interrupted = 0;
        let (answer, model) = match response {
            Ok(r) => r,
            Err(message) => {
                self.enter(Stage::Blocked, message);
                return;
            }
        };
        self.model = model;
        match self.stage {
            Stage::Planning => {
                self.plan = answer;
                self.enter(Stage::Writing, "计划已生成，准备起草");
            }
            Stage::Writing | Stage::Revising => {
                self.revised = self.stage == Stage::Revising;
                self.result = answer;
                self.enter(Stage::Reviewing, "已形成文稿，等待复核");
            }
            Stage::Reviewing => {
                self.feedback = answer;
                if self.feedback.starts_with("通过") {
                    self.enter(Stage::Done, "模型已复核，文字成果可查看");
                } else if !self.revised && self.feedback.starts_with("返工") {
                    self.enter(Stage::Revising, "模型建议修改，已自动安排返工");
                } else {
                    self.checkpoint = Stage::Revising;
                    self.enter(Stage::Blocked, "返工后仍未通过，已停止自动调用");
                }
            }
            _ => unreachable!(),
        }
    }
}

impl Ledger {
    pub fn assign(&mut self, mut input: Brief, profile: &str) -> Validation<()> {
        input.title = input.title.trim().into();
        input.brief = input.brief.trim().into();
        if input.request_id.trim().is_empty() || input.request_id.len() > 128 {
            return Err("请提供有效请求标识".into());
        }
        if let Some(old) = self
            .assignments
            .iter()
            .find(|a| a.input.request_id == input.request_id)
        {
            return if old.input == input {
                Ok(())
            } else {
                Err("同一请求标识对应不同的委派".into())
            };
        }
        if profile.is_empty() {
            return Err("通用委派需要先在主机配置模型".into());
        }
        if !matches!(input.kind.as_str(), "开发" | "调研" | "文档" | "运营")
            || input.title.is_empty()
            || input.title.chars().count() > 80
            || input.title.contains(['\r', '\n'])
            || input.brief.is_empty()
            || input.brief.chars().count() > 8000
        {
            return Err("请检查委派类别、标题和需求长度".into());
        }
        if contains_private(&input.title) || contains_private(&input.brief) {
            return Err("请先移除疑似个人信息、凭证和隐藏控制字符".into());
        }
        self.assignments.insert(
            0,
            Assignment {
                id: id(),
                input,
                stage: Stage::Planning,
                checkpoint: Stage::Planning,
                paused: false,
                attempts: 0,
                model_profile: profile.into(),
                revised: false,
                expires: 0,
                interrupted: 0,
                detail: "等待拆解任务".into(),
                updated_at: now(),
                model: String::new(),
                plan: String::new(),
                result: String::new(),
                feedback: String::new(),
            },
        );
        Ok(())
    }

    pub fn assignment(&mut self, id: &str) -> Validation<&mut Assignment> {
        self.assignments
            .iter_mut()
            .find(|a| a.id == id)
            .ok_or_else(|| "未找到这项委派".into())
    }
    pub fn retry_assignment(&mut self, id: &str, profile: &str) -> Validation<()> {
        let a = self.assignment(id)?;
        if a.stage != Stage::Blocked {
            return Err("只可重试已暂停等待处理的委派".into());
        }
        if profile.is_empty() {
            return Err("请先配置模型".into());
        }
        a.model_profile = profile.into();
        a.interrupted = 0;
        a.enter(a.checkpoint, "已安排从上次未完成的步骤继续");
        Ok(())
    }
    pub fn recover_assignments(&mut self, startup: bool) {
        for a in &mut self.assignments {
            if a.expires == 0 || (!startup && a.expires > now()) {
                continue;
            }
            a.interrupted += 1;
            if a.interrupted >= 2 {
                a.enter(Stage::Blocked, "同一步骤连续中断两次，请检查连接");
            } else {
                a.enter(a.checkpoint, "执行中断，从最近完成的步骤继续");
            }
        }
    }
}

impl Engine {
    pub fn recover_assignments(&self, startup: bool) -> Validation<()> {
        if self.store.read(|l| {
            l.assignments
                .iter()
                .any(|a| a.expires != 0 && (startup || a.expires <= now()))
        }) {
            self.store.change(|l| {
                l.recover_assignments(startup);
                Ok(())
            })?;
        }
        Ok(())
    }
    fn next_assignment(&self) -> Validation<Option<Assignment>> {
        if !self
            .store
            .read(|l| !l.paused && l.assignments.iter().any(Assignment::ready))
        {
            return Ok(None);
        }
        self.store.change(|l| {
            if l.paused {
                return Ok(None);
            }
            let Some(a) = l
                .assignments
                .iter_mut()
                .rev()
                .filter(|a| a.ready())
                .min_by_key(|a| a.updated_at)
            else {
                return Ok(None);
            };
            a.checkpoint = a.stage;
            if a.model_profile != self.model_profile || self.model_profile.is_empty() {
                a.enter(Stage::Blocked, "模型配置已变化，请核对服务商后重新委派");
                return Ok(None);
            }
            a.attempts += 1;
            a.updated_at = now();
            a.expires = now() + 110;
            a.detail = match a.stage {
                Stage::Planning => "正在拆解需求",
                Stage::Writing => "正在按计划起草",
                Stage::Reviewing => "正在复核交付质量",
                Stage::Revising => "正在按复核意见返工",
                _ => unreachable!(),
            }
            .into();
            Ok(Some(a.clone()))
        })
    }
    async fn execute_assignment(&self, a: Assignment) -> Validation<()> {
        let stage = match a.stage {
            Stage::Planning => "planning",
            Stage::Writing => "writing",
            Stage::Reviewing => "reviewing",
            Stage::Revising => "revising",
            _ => unreachable!(),
        };
        let context = json!({"kind":a.input.kind,"title":a.input.title,"brief":a.input.brief,
            "plan":a.plan,"result":a.result,"feedback":a.feedback});
        let call = self.bridges.delegate(stage, context);
        let response = tokio::time::timeout(Duration::from_secs(100), call)
            .await
            .unwrap_or_else(|_| Err("本轮调用超时，请检查模型可用性".into()));
        self.store.change(|l| {
            let item = l.assignment(&a.id)?;
            if item.attempts != a.attempts || item.stage != a.stage || item.expires == 0 {
                return Err("本次执行已失效".into());
            }
            item.finish(response);
            Ok(())
        })
    }
    /// Separate slots keep long model requests from starving scheduled posts.
    pub async fn run_assignments(self) {
        let mut tasks = tokio::task::JoinSet::new();
        let mut interval = tokio::time::interval(Duration::from_millis(450));
        interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        loop {
            interval.tick().await;
            while let Some(result) = tasks.try_join_next() {
                if let Err(err) = result {
                    eprintln!("assignment task stopped: {err}");
                }
            }
            if let Err(err) = self.recover_assignments(false) {
                eprintln!("assignment recovery: {err}");
                continue;
            }
            while tasks.len() < 2 {
                match self.next_assignment() {
                    Ok(Some(a)) => {
                        let engine = self.clone();
                        tasks.spawn(async move {
                            if let Err(err) = engine.execute_assignment(a).await {
                                eprintln!("assignment: {err}");
                            }
                        });
                    }
                    Ok(None) => break,
                    Err(err) => {
                        eprintln!("assignment queue: {err}");
                        break;
                    }
                }
            }
        }
    }
}
