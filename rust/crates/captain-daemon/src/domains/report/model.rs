//! The wire shape of `task.report` (packages/protocol/src/entities/report.ts).

use captain_adapters::StepTokens;
use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SegmentKind {
    // Declared in precedence order: when stretches overlap, the earlier kind owns the time.
    WaitPerson,
    Llm,
    Subagent,
    Tool,
    Captain,
    Idle,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Tokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Of `cache_write`, the one-hour cache (2x input): only for price weights, not on the wire.
    #[serde(skip)]
    pub cache_write_1h: u64,
}

/// What a cache read costs against plain input for a model: the one ratio that differs between
/// Claude models (writes, output and input keep the same ratios). Mac mini check 12/21: with 0.1
/// for sonnet the verifier's priced turns summed to $0.164 against $0.152 billed.
#[must_use]
pub fn read_ratio(model: &str) -> f64 {
    let m = model.to_ascii_lowercase();
    if m.contains("haiku") {
        0.1
    } else if m.contains("fable") {
        0.025
    } else {
        0.05
    }
}

impl Tokens {
    pub fn add(&mut self, o: &Self) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
        self.cache_write_1h += o.cache_write_1h;
    }

    /// Price weight relative to plain input; `read` is the model's cache-read ratio
    /// ([`read_ratio`]). A run's exact total shared out by it lands close to what each turn cost.
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn weight(&self, read: f64) -> f64 {
        let hour = self.cache_write_1h.min(self.cache_write);
        self.input as f64
            + self.output as f64 * 5.0
            + (self.cache_write - hour) as f64 * 1.25
            + hour as f64 * 2.0
            + self.cache_read as f64 * read
    }

    #[must_use]
    pub const fn total_in(&self) -> u64 {
        self.input + self.cache_read + self.cache_write
    }
}

impl From<StepTokens> for Tokens {
    fn from(t: StepTokens) -> Self {
        Self {
            input: t.input,
            output: t.output,
            cache_read: t.cache_read,
            cache_write: t.cache_write,
            cache_write_1h: t.cache_write_1h,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    pub kind: SegmentKind,
    pub start: String,
    pub end: String,
    pub ms: u64,
    pub label: String,
    pub tool: Option<String>,
    pub model: Option<String>,
    pub tokens: Option<Tokens>,
    pub cost_usd: Option<f64>,
    pub ok: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub merged: Option<u64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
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
    /// Everything but `wall_ms`, which is a span and does not add.
    pub fn add(&mut self, o: &Self) {
        self.llm_ms += o.llm_ms;
        self.tool_ms += o.tool_ms;
        self.subagent_ms += o.subagent_ms;
        self.wait_person_ms += o.wait_person_ms;
        self.idle_ms += o.idle_ms;
        self.captain_ms += o.captain_ms;
        self.tokens.add(&o.tokens);
        self.cost_usd += o.cost_usd;
        self.cost_is_estimate |= o.cost_is_estimate;
        self.runs += o.runs;
        self.llm_calls += o.llm_calls;
        self.tool_calls += o.tool_calls;
    }

    pub fn add_kind(&mut self, kind: SegmentKind, ms: u64) {
        match kind {
            SegmentKind::WaitPerson => self.wait_person_ms += ms,
            SegmentKind::Llm => self.llm_ms += ms,
            SegmentKind::Subagent => self.subagent_ms += ms,
            SegmentKind::Tool => self.tool_ms += ms,
            SegmentKind::Captain => self.captain_ms += ms,
            SegmentKind::Idle => self.idle_ms += ms,
        }
    }

    /// Agent time: what the kinds add up to.
    #[must_use]
    pub const fn agent_ms(&self) -> u64 {
        self.llm_ms
            + self.tool_ms
            + self.subagent_ms
            + self.wait_person_ms
            + self.idle_ms
            + self.captain_ms
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    Transcript,
    Events,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportRun {
    pub run_id: String,
    pub task_id: Option<String>,
    pub role: captain_core::RunRole,
    pub model: String,
    pub state: captain_core::RunState,
    pub created_at: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    pub source: Source,
    pub totals: Totals,
    pub segments: Vec<Segment>,
    pub segments_merged: u64,
    pub startup: Option<Startup>,
    pub rewarm: Option<Rewarm>,
    pub context: Option<RunContext>,
}

/// One part of a session's opening prompt (1.35.0).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunContextPart {
    pub kind: captain_adapters::ContextKind,
    pub name: String,
    pub tokens: u64,
    pub start_usd: Option<f64>,
    pub carry_usd: Option<f64>,
    pub used: Option<bool>,
}

/// What a session carried from its first request on (1.35.0).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunContext {
    pub tokens: u64,
    pub parts: Vec<RunContextPart>,
    pub unused_usd: Option<f64>,
    pub skills_listed: Vec<String>,
    pub skills_used: Vec<String>,
}

/// A session's first model call (1.34.0).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Startup {
    pub tokens: Tokens,
    pub cost_usd: Option<f64>,
    pub warm: bool,
}

/// Calls that wrote an expired cache again (1.34.0).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Rewarm {
    pub calls: u64,
    pub tokens: u64,
    pub cost_usd: Option<f64>,
}

/// One role's runs across the tree (1.34.0).
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RoleCost {
    pub role: captain_core::RunRole,
    pub plan_check: bool,
    pub runs: u64,
    pub tokens: Tokens,
    pub cost_usd: f64,
    pub cost_is_estimate: bool,
    pub startup_usd: f64,
    pub rewarm_usd: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportTask {
    pub id: String,
    pub parent_id: Option<String>,
    pub depth: u64,
    pub title: String,
    pub intent: captain_core::TaskIntent,
    pub start: Option<String>,
    pub end: Option<String>,
    pub own: Totals,
    pub subtree: Totals,
    pub run_ids: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    Info,
    Warn,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hint {
    pub rule: &'static str,
    pub severity: Severity,
    pub message: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub saving_ms: Option<u64>,
    pub saving_usd: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskReport {
    pub root_id: String,
    pub generated_at: String,
    pub tasks: Vec<ReportTask>,
    pub runs: Vec<ReportRun>,
    pub hints: Vec<Hint>,
    pub planning: Option<Totals>,
    pub by_role: Vec<RoleCost>,
}
