//! `task.report`'s answer (TECH_DESIGN §22, protocol 1.20.0), parsed leniently: the same shape the
//! TUI's report reads, kept here because the desktop links only the protocol and client crates.

use crate::{t, tf};
use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Copy, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Tokens {
    /// Everything the model read: fresh input and both kinds of cache.
    #[must_use]
    pub fn read(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Totals {
    pub wall_ms: u64,
    pub llm_ms: u64,
    pub tool_ms: u64,
    pub subagent_ms: u64,
    pub wait_person_ms: u64,
    pub idle_ms: u64,
    pub captain_ms: u64,
    pub tokens: Tokens,
    pub cost_usd: f64,
    pub cost_is_estimate: bool,
    pub runs: u64,
    pub llm_calls: u64,
    pub tool_calls: u64,
}

impl Totals {
    /// Milliseconds by kind, in [`Kind::ALL`] order.
    #[must_use]
    pub fn by_kind(&self) -> [u64; 6] {
        [
            self.llm_ms,
            self.tool_ms,
            self.subagent_ms,
            self.wait_person_ms,
            self.captain_ms,
            self.idle_ms,
        ]
    }

    #[must_use]
    pub fn agent_ms(&self) -> u64 {
        self.by_kind().iter().sum()
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Segment {
    pub kind: String,
    pub start: String,
    pub end: String,
    pub ms: u64,
    pub label: String,
    pub tool: Option<String>,
    pub model: Option<String>,
    pub tokens: Option<Tokens>,
    pub cost_usd: Option<f64>,
    pub ok: Option<bool>,
    pub merged: Option<u64>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Run {
    pub run_id: String,
    pub task_id: Option<String>,
    pub role: String,
    pub model: String,
    pub state: String,
    pub created_at: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub source: String,
    pub totals: Totals,
    pub segments: Vec<Segment>,
    pub segments_merged: u64,
    /// 1.34.0: the session's first model call.
    pub startup: Option<Startup>,
    pub rewarm: Option<Rewarm>,
    /// 1.35.0: the opening prompt in parts.
    pub context: Option<Context>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Startup {
    pub tokens: Tokens,
    pub cost_usd: Option<f64>,
    pub warm: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Rewarm {
    pub calls: u64,
    pub tokens: u64,
    pub cost_usd: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct ContextPart {
    pub kind: String,
    pub name: String,
    pub tokens: u64,
    pub start_usd: Option<f64>,
    pub carry_usd: Option<f64>,
    pub used: Option<bool>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Context {
    pub tokens: u64,
    pub parts: Vec<ContextPart>,
    pub unused_usd: Option<f64>,
    pub skills_listed: Vec<String>,
    pub skills_used: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct RoleCost {
    pub role: String,
    pub plan_check: bool,
    pub runs: u64,
    pub tokens: Tokens,
    pub cost_usd: f64,
    pub cost_is_estimate: bool,
    pub startup_usd: f64,
    pub rewarm_usd: f64,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Task {
    pub id: String,
    pub parent_id: Option<String>,
    pub depth: usize,
    pub title: String,
    pub intent: String,
    pub start: Option<String>,
    pub end: Option<String>,
    pub own: Totals,
    pub subtree: Totals,
    pub run_ids: Vec<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Hint {
    pub rule: String,
    pub severity: String,
    pub message: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub saving_ms: Option<u64>,
    pub saving_usd: Option<f64>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Report {
    pub root_id: String,
    pub generated_at: String,
    pub tasks: Vec<Task>,
    pub runs: Vec<Run>,
    pub hints: Vec<Hint>,
    /// 1.34.0: the tree's plan checks, kept out of `runs`.
    pub planning: Option<Totals>,
    pub by_role: Vec<RoleCost>,
}

impl Report {
    /// # Errors
    /// When the value is not a report.
    pub fn parse(v: &Value) -> Result<Self, String> {
        Self::deserialize(v).map_err(|e| e.to_string())
    }

    #[must_use]
    pub fn root(&self) -> Option<&Task> {
        self.tasks
            .iter()
            .find(|t| t.id == self.root_id)
            .or(self.tasks.first())
    }

    #[must_use]
    pub fn task(&self, id: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }
}

/// What a stretch of time was spent on. The view gives each its own colour, none of them red or
/// green (those mean "needs you" and "succeeded"), and its own icon so it reads without colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Kind {
    Llm,
    Tool,
    Subagent,
    WaitPerson,
    Captain,
    Idle,
}

impl Kind {
    /// The order of the bar and the legend, which is also [`Totals::by_kind`]'s.
    pub const ALL: [Self; 6] = [
        Self::Llm,
        Self::Tool,
        Self::Subagent,
        Self::WaitPerson,
        Self::Captain,
        Self::Idle,
    ];

    #[must_use]
    pub fn parse(s: &str) -> Option<Self> {
        Some(match s {
            "llm" => Self::Llm,
            "tool" => Self::Tool,
            "subagent" => Self::Subagent,
            "wait_person" => Self::WaitPerson,
            "captain" => Self::Captain,
            "idle" => Self::Idle,
            _ => return None,
        })
    }

    #[must_use]
    pub fn icon(self) -> &'static str {
        match self {
            Self::Llm => "🧠",
            Self::Tool => "🔧",
            Self::Subagent => "🤖",
            Self::WaitPerson => "✋",
            Self::Captain => "🧭",
            Self::Idle => "💤",
        }
    }

    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Llm => "LLM",
            Self::Tool => t!("脚本·工具", "Scripts·tools"),
            Self::Subagent => t!("子 agent", "Subagents"),
            Self::WaitPerson => t!("等人", "Waiting for people"),
            Self::Captain => "Captain",
            Self::Idle => t!("空闲", "Idle"),
        }
    }
}

/// The session-log parser labels in English; the few fixed forms read better in the UI's words.
#[must_use]
pub fn local_label(label: &str) -> String {
    if label == "waiting for input" {
        return t!("等输入", "Waiting for input").into();
    }
    if label == "waiting for subtasks" {
        return t!("等子任务", "Waiting for subtasks").into();
    }
    if let Some(text) = label.strip_prefix("reply: ") {
        return tf!("回复：{text}", "Reply: {text}");
    }
    if let Some(why) = label.strip_prefix("API error: ") {
        return tf!("API 出错：{why}", "API error: {why}");
    }
    if let Some(tools) = label.strip_prefix("→ ") {
        return tf!("调用 {tools}", "Calls {tools}");
    }
    label.to_owned()
}

#[must_use]
pub fn state_name(s: &str) -> &str {
    match s {
        "queued" => t!("排队中", "Queued"),
        "starting" => t!("启动中", "Starting"),
        "working" => t!("工作中", "Working"),
        "idle" => t!("空闲", "Idle"),
        "waiting_permission" => t!("等授权", "Awaiting permission"),
        "errored" => t!("出错", "Error"),
        "stuck" => t!("卡住", "Stuck"),
        "exited" => t!("已结束", "Ended"),
        "killed" => t!("被停止", "Stopped"),
        "interrupted" => t!("被中断", "Interrupted"),
        other => other,
    }
}

/// The run's role as the app says it; an unknown role shows as the daemon names it.
#[must_use]
pub fn role_name(s: &str) -> &str {
    match s {
        "captain" => "Captain",
        "leader" => t!("负责人", "Leader"),
        "worker" => t!("执行", "Worker"),
        "verifier" => t!("验收", "Verifier"),
        other => other,
    }
}
