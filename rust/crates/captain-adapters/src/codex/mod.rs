//! The adapter for the Codex CLI (TECH_DESIGN §7.6). Measured with codex-cli 0.180.0.

pub mod hooks;
mod instructions;
pub mod launch;
pub mod permissions;
mod price;
pub mod screen;
mod servers;
pub(crate) mod session_log;
mod toml;
mod translate;

pub use launch::is_codex_model;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};

use crate::claude_code::translate::Translator;
use crate::claude_code::{
    approval_reply, bracketed_paste, posting, prompt_note_reply, refusal_reply,
};
use crate::types::{
    Adapter, AgentEvent, ApprovalDecision, Approvals, Capabilities, ClosingReply, Judged,
    LaunchPlan, MessageSource, PlanError, Posting, RawSignal, RunContext, ScreenProbe, SendAction,
    SessionCommand, SessionStep, SignalSource, SpawnSpec, ToolStep, ToolTalk,
};

/// Heads what the person did not write: Codex takes every message for theirs.
const RELAYED: &str = "[from Quoll, not typed by the person]";

/// Ctrl-D, which ends the session from an empty prompt.
const QUIT: &str = "\u{4}";

#[derive(Debug, Default)]
pub struct Codex {
    /// Codex took over Claude's hooks, names and payloads.
    hooks: Translator,
    /// Dollars each run spent so far. A resumed session is a new run and counts from 0.
    spent: Mutex<HashMap<String, f64>>,
}

impl Codex {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

impl Adapter for Codex {
    fn id(&self) -> &'static str {
        "codex"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: true,
            signals: SignalSource::Hooks,
            tool_allow_list: false,
            approvals: Approvals::Decide,
            headless: false,
            auto_judges: Judged::LeavingSandbox,
        }
    }

    fn names_own_session(&self) -> bool {
        true
    }

    fn failures_in_log(&self) -> bool {
        true
    }

    fn tools_outlive_turns(&self) -> bool {
        true
    }

    fn plan(&self, spec: &SpawnSpec) -> Result<LaunchPlan, PlanError> {
        launch::plan(spec)
    }

    /// Typed while it works, a message is read after the next tool call.
    fn send(
        &self,
        _ctx: &RunContext<'_>,
        text: &str,
        _msg_id: &str,
        from: MessageSource,
    ) -> Result<Vec<SendAction>, PlanError> {
        let bytes = match from {
            MessageSource::User => bracketed_paste(text),
            MessageSource::Relay => bracketed_paste(&format!("{RELAYED}\n{text}")),
        };
        Ok(vec![SendAction::Pty {
            bytes,
            require_input_prompt: true,
        }])
    }

    fn interrupt(&self, _ctx: &RunContext<'_>) -> Option<SendAction> {
        None
    }

    fn exit(&self, _ctx: &RunContext<'_>) -> Vec<SendAction> {
        vec![SendAction::Pty {
            bytes: QUIT.into(),
            require_input_prompt: true,
        }]
    }

    fn translate(&self, raw: &RawSignal, ctx: &RunContext<'_>) -> Vec<AgentEvent> {
        let mut events = translate::translate(&self.hooks, raw, ctx);
        if let Some(usd) = translate::cost(raw) {
            let mut spent = self.spent.lock().unwrap_or_else(PoisonError::into_inner);
            let total = spent.entry(ctx.run_id.to_owned()).or_default();
            *total += usd;
            events.push(translate::spent(*total));
        }
        events
    }

    fn tool_step(&self, raw: &RawSignal) -> Option<ToolStep> {
        translate::tool_step(raw)
    }

    fn tool_talk(&self, raw: &RawSignal) -> Vec<ToolTalk> {
        translate::tool_talk(raw).into_iter().collect()
    }

    fn is_at_input_prompt(&self, screen: &ScreenProbe) -> bool {
        screen::is_at_input_prompt(screen)
    }

    fn approval_reply(&self, decision: &ApprovalDecision) -> Option<String> {
        Some(approval_reply(decision))
    }

    fn prompt_note_reply(&self, note: &str) -> Option<String> {
        Some(prompt_note_reply(note))
    }

    fn posting(&self, signal: &str, payload: &serde_json::Value) -> Option<Posting> {
        posting(signal, payload)
    }

    fn refusal_reply(&self, why: &str) -> Option<String> {
        Some(refusal_reply(why))
    }

    fn session_commands(&self, log: &str) -> Vec<SessionCommand> {
        session_log::commands(log)
    }

    fn session_log_dirs(&self, env: &BTreeMap<String, String>, session_ref: &str) -> Vec<PathBuf> {
        session_log::dirs(env, session_ref)
    }

    fn session_steps(&self, log: &str) -> Vec<SessionStep> {
        session_log::steps(log)
    }

    fn session_closing(&self, log: &str) -> Option<ClosingReply> {
        session_log::closing(log)
    }

    fn forget(&self, run_id: &str) {
        self.hooks.forget(run_id);
        self.spent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(run_id);
    }
}
