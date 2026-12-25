//! A session as read back from the agent's own log: its steps, its opening prompt and its last words.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

/// What a step of an agent session was (`task.report`). `Idle` is a live session between a turn's
/// end and the next input.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    Llm,
    Tool,
    Subagent,
    Idle,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StepTokens {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
    /// Of `cache_write`, written to the one-hour cache, which costs 2x input against 1.25x for
    /// five minutes; Claude Code wrote only that in the 12/21 benchmark.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub cache_write_1h: u64,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// What one part of a session's opening prompt is (`task.report` 1.35.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ContextKind {
    /// One tool's definition; `name` is the tool.
    Tool,
    /// The agent's own system prompt.
    System,
    /// Captain's role prompt.
    Role,
    /// Something the agent adds before the first turn: the skill list, sandbox rules, hook text.
    Attachment,
    /// The task's brief: the first prompt.
    Brief,
    /// Reminders and context the agent adds that are none of the above.
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContextPart {
    pub kind: ContextKind,
    pub name: String,
    /// Estimated from its text, scaled so the parts add up to the exact total.
    pub tokens: u64,
}

/// A session's opening prompt, split into parts, and what the session then used of it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct SessionContext {
    /// Exact: everything the first request read.
    pub tokens: u64,
    /// In the order the cache sees them: tools, system prompt, messages.
    pub parts: Vec<ContextPart>,
    /// Tool name → calls in the whole session (sub-agents' calls not counted).
    pub tools_called: BTreeMap<String, u64>,
    pub skills_listed: Vec<String>,
    /// Skill name → times it was loaded.
    pub skills_used: BTreeMap<String, u64>,
}

/// One step of a session, read back from the agent's own session log after the fact. Times are
/// ISO-8601 UTC with milliseconds. Steps come in start order; parallel tool calls overlap.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStep {
    pub kind: StepKind,
    pub start: String,
    pub end: String,
    /// One line for people: the command, the file, "model reply". Untrusted agent output.
    pub label: String,
    pub tool: Option<String>,
    pub model: Option<String>,
    pub tokens: Option<StepTokens>,
    pub ok: Option<bool>,
    /// What makes two calls "the same" for repeat detection: the normalized command or path.
    pub key: Option<String>,
}

/// One shell command of a session. Untrusted agent output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionCommand {
    /// ISO-8601 UTC, like `end`.
    pub start: String,
    pub end: String,
    pub command: String,
    /// `None`: it has no result yet.
    pub ok: Option<bool>,
}

/// The words a session's last finished turn ended with. Untrusted agent output.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ClosingReply {
    /// Markdown, as the agent wrote it.
    pub text: String,
    /// ISO-8601 UTC.
    pub at: String,
}

/// Begins what the daemon says to a leader whose turn ended on a question nobody will read. The
/// reply to it ("settled", or that a card is made) is not the result: the words before it are.
pub const QUESTIONS_NOT_ASKED: &str = "[questions not asked]";
