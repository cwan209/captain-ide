//! The adapter for Gemini, through Google's Antigravity CLI (`agy`): the Gemini CLI itself takes no
//! personal account since 6/2026. Measured with agy 1.6.4.

pub mod hooks;
mod instructions;
pub mod launch;
pub mod log;
mod permissions;
pub mod price;
pub mod screen;
mod translate;

pub use launch::is_gemini_model;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};

use serde_json::{Value, json};

use crate::claude_code::translate::Translator;
use crate::claude_code::{ClaudeCode, bracketed_paste, posting};
use crate::types::{
    Adapter, AgentEvent, ApprovalDecision, Approvals, Capabilities, CheckCall, ClosingReply,
    Judged, LaunchPlan, MessageSource, PlanError, Posting, RawSignal, RunContext, ScreenProbe,
    SendAction, SessionCommand, SessionStep, SignalSource, SpawnSpec, ToolStep,
};

/// Heads what the person did not write: agy takes every message for theirs.
pub(crate) const RELAYED: &str = "[from Quoll, not typed by the person]";

/// Ctrl-D twice, which ends the session from an empty prompt.
const QUIT: &str = "\u{4}\u{4}";

#[derive(Debug, Default)]
pub struct Gemini {
    /// `capi hook` gives agy's calls the names and payloads of Claude's.
    hooks: Translator,
    claude: ClaudeCode,
    seen: Mutex<HashMap<String, translate::Seen>>,
}

impl Gemini {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }
}

fn denied(why: &str) -> String {
    json!({ "decision": "deny", "reason": why }).to_string()
}

impl Adapter for Gemini {
    fn id(&self) -> &'static str {
        "gemini"
    }

    fn capabilities(&self) -> Capabilities {
        Capabilities {
            resume: true,
            signals: SignalSource::Hooks,
            tool_allow_list: false,
            approvals: Approvals::Decide,
            headless: false,
            auto_judges: Judged::Nothing,
        }
    }

    fn names_own_session(&self) -> bool {
        true
    }

    fn tools_outlive_turns(&self) -> bool {
        true
    }

    fn plan(&self, spec: &SpawnSpec) -> Result<LaunchPlan, PlanError> {
        launch::plan(spec)
    }

    /// Typed while it works, a message is read after the tool that runs.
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
        let mut all = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        let seen = all.entry(ctx.run_id.to_owned()).or_default();
        translate::translate(&self.hooks, seen, raw, ctx)
    }

    fn tool_step(&self, raw: &RawSignal) -> Option<ToolStep> {
        crate::claude_code::activity::tool_step(raw)
    }

    fn check_call(&self, raw: &RawSignal) -> Option<CheckCall> {
        self.claude.check_call(raw)
    }

    fn is_at_input_prompt(&self, screen: &ScreenProbe) -> bool {
        screen::is_at_input_prompt(screen)
    }

    // What needs no card is the same for every agent.
    fn asks_only_to_read(&self, signal: &str, payload: &Value, captain_home: &Path) -> bool {
        self.claude.asks_only_to_read(signal, payload, captain_home)
    }

    fn only_ends(&self, signal: &str, payload: &Value) -> Vec<i32> {
        self.claude.only_ends(signal, payload)
    }

    fn runs_own_code(&self, signal: &str, payload: &Value, folder: &Path, home: &Path) -> bool {
        self.claude.runs_own_code(signal, payload, folder, home)
    }

    fn exact_call(&self, signal: &str, payload: &Value) -> Option<String> {
        self.claude.exact_call(signal, payload)
    }

    fn posting(&self, signal: &str, payload: &Value) -> Option<Posting> {
        posting(signal, payload)
    }

    fn refusal_reply(&self, why: &str) -> Option<String> {
        Some(denied(why))
    }

    /// `allow` alone would leave the call to agy's own rules, which ask in its terminal.
    fn approval_reply(&self, decision: &ApprovalDecision) -> Option<String> {
        Some(if decision.allow {
            json!({ "decision": "auto_approve" }).to_string()
        } else {
            denied(
                decision
                    .message
                    .as_deref()
                    .unwrap_or("Denied by the user in Quoll."),
            )
        })
    }

    fn prompt_note_reply(&self, note: &str) -> Option<String> {
        let said = json!({ "systemMessage": { "systemMessage": note } });
        Some(json!({ "injectSteps": [said] }).to_string())
    }

    fn session_log_paths(
        &self,
        env: &BTreeMap<String, String>,
        _cwd: &str,
        session_ref: &str,
    ) -> Vec<PathBuf> {
        log::path(env, session_ref).into_iter().collect()
    }

    fn session_commands(&self, log: &str) -> Vec<SessionCommand> {
        log::commands(log)
    }

    fn session_steps(&self, log: &str) -> Vec<SessionStep> {
        log::steps(log)
    }

    fn session_closing(&self, log: &str) -> Option<ClosingReply> {
        log::closing(log)
    }

    fn forget(&self, run_id: &str) {
        self.hooks.forget(run_id);
        let mut all = self.seen.lock().unwrap_or_else(PoisonError::into_inner);
        all.remove(run_id);
    }
}
