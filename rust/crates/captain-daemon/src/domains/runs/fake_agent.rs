//! Test mode only (`CAPTAIN_TEST=1` + `CAPTAIN_TEST_FAKE_AGENT`): the black-box harness replaces
//! `claude` with its scripted fake agent. Everything else, settings and hooks included, is the
//! real Claude adapter, so the hook path under test is the production one (TS
//! `domains/runs/fakeAgent.ts`, test/blackbox/README.md).

use std::collections::BTreeMap;
use std::sync::Arc;

use captain_adapters::{
    Adapter, AgentEvent, ApprovalDecision, Capabilities, LaunchPlan, MessageSource, PlanError,
    RawSignal, RunContext, ScreenProbe, SendAction, SessionStep, SpawnSpec,
};

pub struct FakeAgent {
    pub inner: Arc<dyn Adapter>,
    /// test/fake-agent entry script.
    pub entry: String,
    pub node_path: String,
    pub host_env: BTreeMap<String, String>,
}

impl std::fmt::Debug for FakeAgent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FakeAgent")
            .field("entry", &self.entry)
            .finish_non_exhaustive()
    }
}

const PASSTHROUGH: [&str; 4] = [
    "FAKE_AGENT_SCRIPTS_DIR",
    "FAKE_AGENT_LOG_DIR",
    "FAKE_AGENT_TRUST",
    "FAKE_AGENT_CLAUDE_LOG",
];

impl Adapter for FakeAgent {
    fn id(&self) -> &'static str {
        self.inner.id()
    }
    fn capabilities(&self) -> Capabilities {
        self.inner.capabilities()
    }
    fn names_own_session(&self) -> bool {
        self.inner.names_own_session()
    }
    fn failures_in_log(&self) -> bool {
        self.inner.failures_in_log()
    }

    fn tools_outlive_turns(&self) -> bool {
        self.inner.tools_outlive_turns()
    }
    fn plan(&self, spec: &SpawnSpec) -> Result<LaunchPlan, PlanError> {
        let mut plan = self.inner.plan(spec)?;
        let role = serde_json::to_value(spec.role)
            .ok()
            .and_then(|v| v.as_str().map(str::to_uppercase))
            .unwrap_or_default();
        // A script per model first (`FAKE_AGENT_SCRIPT_WORKER_SONNET`), so the variants of one
        // trial can behave differently.
        let model: String = spec
            .model
            .chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() {
                    c.to_ascii_uppercase()
                } else {
                    '_'
                }
            })
            .collect();
        let script = self
            .host_env
            .get(&format!("FAKE_AGENT_SCRIPT_{role}_{model}"))
            .or_else(|| self.host_env.get(&format!("FAKE_AGENT_SCRIPT_{role}")))
            .cloned()
            .unwrap_or_else(|| "default".to_owned());
        let mut args = vec![self.entry.clone(), "--script".into(), script];
        args.append(&mut plan.args);
        plan.args = args;
        plan.file.clone_from(&self.node_path);
        for key in PASSTHROUGH {
            if let Some(v) = self.host_env.get(key) {
                plan.env.insert(key.to_owned(), v.clone());
            }
        }
        Ok(plan)
    }
    fn send(
        &self,
        ctx: &RunContext<'_>,
        text: &str,
        msg_id: &str,
        from: MessageSource,
    ) -> Result<Vec<SendAction>, PlanError> {
        self.inner.send(ctx, text, msg_id, from)
    }
    fn interrupt(&self, ctx: &RunContext<'_>) -> Option<SendAction> {
        self.inner.interrupt(ctx)
    }
    fn exit(&self, ctx: &RunContext<'_>) -> Vec<SendAction> {
        self.inner.exit(ctx)
    }
    fn translate(&self, raw: &RawSignal, ctx: &RunContext<'_>) -> Vec<AgentEvent> {
        self.inner.translate(raw, ctx)
    }
    fn tool_step(&self, raw: &RawSignal) -> Option<captain_adapters::ToolStep> {
        self.inner.tool_step(raw)
    }
    fn tool_talk(&self, raw: &RawSignal) -> Vec<captain_adapters::ToolTalk> {
        self.inner.tool_talk(raw)
    }
    fn check_call(&self, raw: &RawSignal) -> Option<captain_adapters::CheckCall> {
        self.inner.check_call(raw)
    }
    fn is_at_input_prompt(&self, screen: &ScreenProbe) -> bool {
        self.inner.is_at_input_prompt(screen)
    }
    fn dismiss_popup(&self, screen: &ScreenProbe) -> Option<&'static str> {
        self.inner.dismiss_popup(screen)
    }
    fn draft_aside_keys(&self, screen: &ScreenProbe) -> Option<&'static str> {
        self.inner.draft_aside_keys(screen)
    }
    fn draft_back_keys(&self, screen: &ScreenProbe) -> Option<&'static str> {
        self.inner.draft_back_keys(screen)
    }
    fn recall_keys(&self) -> Option<captain_adapters::RecallKeys> {
        self.inner.recall_keys()
    }
    fn message_states(
        &self,
        log: &str,
        messages: &[(&str, &str)],
    ) -> Vec<captain_adapters::InputState> {
        self.inner.message_states(log, messages)
    }

    fn input_state(&self, log: &str, text: &str) -> captain_adapters::InputState {
        self.inner.input_state(log, text)
    }
    fn pulled_back(&self, log: &str) -> Vec<String> {
        self.inner.pulled_back(log)
    }
    fn box_has_text(&self, screen: &ScreenProbe) -> bool {
        self.inner.box_has_text(screen)
    }
    fn asks_only_to_read(
        &self,
        signal: &str,
        payload: &serde_json::Value,
        captain_home: &std::path::Path,
    ) -> bool {
        self.inner.asks_only_to_read(signal, payload, captain_home)
    }
    fn only_ends(&self, signal: &str, payload: &serde_json::Value) -> Vec<i32> {
        self.inner.only_ends(signal, payload)
    }
    fn posting(
        &self,
        signal: &str,
        payload: &serde_json::Value,
    ) -> Option<captain_adapters::Posting> {
        self.inner.posting(signal, payload)
    }
    fn refusal_reply(&self, why: &str) -> Option<String> {
        self.inner.refusal_reply(why)
    }
    fn runs_own_code(
        &self,
        signal: &str,
        payload: &serde_json::Value,
        folder: &std::path::Path,
        captain_home: &std::path::Path,
    ) -> bool {
        self.inner
            .runs_own_code(signal, payload, folder, captain_home)
    }
    fn exact_call(&self, signal: &str, payload: &serde_json::Value) -> Option<String> {
        self.inner.exact_call(signal, payload)
    }
    fn stray_prompt_reply(&self, prompt: &str) -> Option<String> {
        self.inner.stray_prompt_reply(prompt)
    }
    fn prompt_note_reply(&self, note: &str) -> Option<String> {
        self.inner.prompt_note_reply(note)
    }
    fn approval_reply(&self, decision: &ApprovalDecision) -> Option<String> {
        self.inner.approval_reply(decision)
    }
    fn forget(&self, run_id: &str) {
        self.inner.forget(run_id);
    }
    // The fake writes Claude's transcript where Claude would (FAKE_AGENT_CLAUDE_LOG=1).
    fn session_log_paths(
        &self,
        env: &BTreeMap<String, String>,
        cwd: &str,
        session_ref: &str,
    ) -> Vec<std::path::PathBuf> {
        self.inner.session_log_paths(env, cwd, session_ref)
    }
    fn session_steps(&self, log: &str) -> Vec<SessionStep> {
        self.inner.session_steps(log)
    }
    fn session_unchecked(&self, log: &str, since: &str) -> bool {
        self.inner.session_unchecked(log, since)
    }
}
