//! What an agent did, in words every adapter shares.

use serde::{Deserialize, Serialize};

use super::Origin;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ref {
    pub kind: RefKind,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    Pr,
    Url,
    File,
    Commit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionSource {
    Startup,
    Resume,
    Fork,
    Clear,
    Compact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedKind {
    WorkspaceTrust,
    Network,
    /// Another question Claude asks before it starts a session; the detail is what it asks.
    StartDialog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    RateLimit,
    Api,
    Auth,
    /// Claude does not know the model, or the account may not use it.
    Model,
    /// The run hit its `--max-budget-usd` cap and stopped working (§21.4).
    Budget,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    Statusline,
    Stream,
}

/// Agent-neutral events (§8.1). Everything else in the daemon consumes only these and never reads
/// raw agent fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum AgentEvent {
    #[serde(rename_all = "camelCase")]
    SessionStarted {
        session_ref: String,
        source: SessionSource,
    },
    /// Input that starts or joins a turn.
    #[serde(rename_all = "camelCase")]
    UserInput {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        msg_id: Option<String>,
        mid_turn: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        origin: Option<Origin>,
    },
    TurnStarted,
    AssistantText {
        text: String,
    },
    ToolCall {
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        answers: Option<Vec<String>>,
        summary: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        ok: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        refs: Option<Vec<Ref>>,
        /// The PR this call opened, as opposed to those its output mentions (`refs`). For the
        /// daemon only: not part of the event's recorded shape.
        #[serde(skip)]
        opened_pr: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    TurnEnded {
        #[serde(skip_serializing_if = "Option::is_none")]
        last_message: Option<String>,
        background_work: bool,
    },
    #[serde(rename_all = "camelCase")]
    NeedsApproval {
        request_id: String,
        tool: String,
        detail: String,
    },
    Blocked {
        kind: BlockedKind,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    Error {
        kind: ErrorKind,
        message: String,
        retryable: bool,
    },
    /// The account has used up a limit, which resets at this time (ms since 1970).
    #[serde(rename_all = "camelCase")]
    LimitUsedUp {
        resets_at: i64,
    },
    Interrupted,
    SessionEnded {
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Cost and context, cumulative for the session.
    #[serde(rename_all = "camelCase")]
    Usage {
        source: UsageSource,
        estimate: bool,
        #[serde(skip_serializing_if = "Option::is_none", serialize_with = "js_number")]
        cost_usd: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tokens_in: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tokens_out: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ctx_tokens: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ctx_window: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none", serialize_with = "js_number")]
        ctx_pct: Option<f64>,
    },
}

/// Numbers as JavaScript writes them: a whole number has no fraction (`6`, not `6.0`).
#[allow(clippy::ref_option, clippy::cast_possible_truncation)]
fn js_number<S: serde::Serializer>(n: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    match n {
        Some(v) if v.fract() == 0.0 && v.abs() < 9e15 => s.serialize_i64(*v as i64),
        Some(v) => s.serialize_f64(*v),
        None => s.serialize_none(),
    }
}
