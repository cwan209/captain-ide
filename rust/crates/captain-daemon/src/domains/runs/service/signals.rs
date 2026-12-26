//! Agent signals: hooks, stream lines, screen changes, the trust dialog.

use std::path::Path;

use captain_adapters::{AgentEvent, Approvals, BlockedKind, RawSignal, RunContext};
use captain_core::{
    AskKind, Confidence, Run, RunRole, RunState, TaskIntent, UpdateRunParams, UsageParams,
};
use serde_json::Value;

use super::super::reduce::{is_late, state_after};
use super::RESTARTED_AT_TRUST;
use super::failed_turn::not_started_on;
use crate::files::keep;
use crate::run_control::{AgentEventMsg, CheckSeen, ToolHeard};
use crate::supervisor;

use super::{
    ANSWER_IN_TERMINAL, BLOCKED_AT_TRUST, IN_BACKGROUND, MAX_TRUST_STARTS, NeedsUser, Queued,
    Request, Restart, Runs, TURN_FILE, agent_state, lock, moved_on, source_name,
};

impl Runs {
    // ---- signals -----------------------------------------------------------------------------

    /// `capi hook <event>` → run.signal.
    pub fn ingest_hook(
        &self,
        run_id: &str,
        event: &str,
        payload: Value,
        at: Option<String>,
    ) -> Vec<AgentEvent> {
        self.ingest(
            run_id,
            &RawSignal::Hook {
                name: event.to_owned(),
                data: payload,
            },
            at,
        )
    }

    /// Says of each prompt whose words it holds; `None` stays for one that nobody here wrote.
    fn name_writers(&self, run_id: &str, events: &mut [AgentEvent]) {
        let mut st = lock(&self.st);
        for event in events {
            match event {
                AgentEvent::UserInput { text, origin, .. } => {
                    *origin = st.written.who(run_id, text);
                    if origin.is_none() {
                        tracing::warn!(run_id, "Quoll got a prompt that nobody here wrote");
                    }
                }
                AgentEvent::TurnEnded { .. } | AgentEvent::Interrupted => {
                    st.written.turn_ended(run_id);
                }
                _ => {}
            }
        }
    }

    /// What Captain is told, by the hook that brought it, about a prompt that nobody here wrote.
    #[must_use]
    pub fn not_the_persons(&self, run_id: &str, events: &[AgentEvent]) -> Option<String> {
        let run = self.get(run_id).ok()?;
        if run.role != RunRole::Captain {
            return None;
        }
        let text = events.iter().find_map(|e| match e {
            AgentEvent::UserInput {
                text, origin: None, ..
            } => Some(text),
            _ => None,
        })?;
        self.adapter(&run.adapter).ok()?.stray_prompt_reply(text)
    }

    /// The words in a prompt of Captain's that the person wrote.
    #[must_use]
    pub fn persons_words<'a>(&self, run_id: &str, events: &'a [AgentEvent]) -> Option<&'a str> {
        let words = events.iter().find_map(|e| match e {
            AgentEvent::UserInput {
                text,
                origin: Some(captain_adapters::Origin::User),
                ..
            } => Some(text.as_str()),
            _ => None,
        })?;
        (self.get(run_id).ok()?.role == RunRole::Captain).then_some(words)
    }

    /// The reply that puts `note` beside the prompt whose hook is waiting.
    #[must_use]
    pub fn prompt_note(&self, run_id: &str, note: &str) -> Option<String> {
        let run = self.get(run_id).ok()?;
        self.adapter(&run.adapter).ok()?.prompt_note_reply(note)
    }

    /// What a worker is told beside a prompt it gets while its task is handed over: a question does
    /// not end the check (Luke 12/24: "done?" set his task back to todo). Whether the words ask for
    /// more work only the worker can tell, so it is the one to take the task back.
    #[must_use]
    pub fn said_during_check(&self, run_id: &str, events: &[AgentEvent]) -> Option<String> {
        if !events
            .iter()
            .any(|e| matches!(e, AgentEvent::UserInput { .. }))
        {
            return None;
        }
        let run = self.get(run_id).ok()?;
        if run.role != RunRole::Worker || run.trial_id.is_some() {
            return None;
        }
        let id = run.task_id.as_deref()?;
        let task = self.store.query(|c| c.task_get(id)).ok()?.task.task;
        if task.intent != TaskIntent::Verify {
            return None;
        }
        let note = format!(
            "[system] You handed this task over and its check goes on while you answer. If the message is a question or a remark, answer it and nothing else, and where it asks whether the work is done, say that the check still goes on: change no file, commit nothing and leave the task's status alone. If it asks for more work, or the work turns out not to be finished, first take the task back with `capi task set {id} --intent todo --expect-version {}`, which ends the check; then do the work, commit it and hand the task over again.",
            task.version
        );
        self.adapter(&run.adapter).ok()?.prompt_note_reply(&note)
    }

    /// `capi run heartbeat`: liveness for the reaper, no state change.
    pub fn heartbeat(&self, run_id: &str, note: Option<&str>) {
        let signal = note.map_or_else(
            || "heartbeat".to_owned(),
            |n| format!("heartbeat:{}", n.chars().take(80).collect::<String>()),
        );
        self.touch(run_id, Some(signal), None);
    }

    /// One native signal (hook, stream line, screen probe) → neutral events → run state.
    #[allow(clippy::too_many_lines)]
    pub fn ingest(&self, run_id: &str, raw: &RawSignal, at: Option<String>) -> Vec<AgentEvent> {
        let at = at.unwrap_or_else(|| self.rt.clock.now_iso());
        let (source, name) = source_name(raw);
        let Ok(mut run) = self.get(run_id) else {
            tracing::warn!(run_id, source, name, "signal for unknown run dropped");
            return Vec::new();
        };
        if run.state.is_terminal() {
            return Vec::new();
        }
        // No plan: the process belongs to an earlier daemon (a spooled hook), already interrupted.
        let Some(plan) = self.plan_of(&run.id) else {
            return Vec::new();
        };
        let Ok(adapter) = self.adapter(&run.adapter) else {
            return Vec::new();
        };
        let ctx = RunContext {
            run_id: &run.id,
            state: if self.on_its_queue(&run) {
                agent_state(RunState::Working)
            } else {
                agent_state(run.state)
            },
            plan: &plan,
        };
        let child = self.is_from_a_child(&run, raw);
        // The child waits for the person's answer, and nobody else would show its question.
        if child && name != "PermissionRequest" {
            return Vec::new();
        }
        if let Some(step) = adapter.tool_step(raw) {
            self.note_step(&run, step);
        }
        if run.role == RunRole::Verifier {
            for talk in adapter.tool_talk(raw) {
                self.rt.bus.emit(&ToolHeard(run.id.clone(), talk));
            }
        }
        if matches!(run.role, RunRole::Worker | RunRole::Verifier)
            && run.trial_id.is_none()
            && let Some(call) = adapter.check_call(raw)
        {
            let run = run.clone();
            self.rt.bus.emit(&CheckSeen { run, call });
        }
        let mut events = adapter.translate(raw, &ctx);
        if run.role == RunRole::Captain {
            self.name_writers(&run.id, &mut events);
        }
        if let RawSignal::Hook { name, data } = raw
            && name == "PostToolUseFailure"
            && let Some(error) = data.get("error").and_then(Value::as_str)
        {
            self.on_tool_failure(&run, error);
        }
        let confidence = if source == "screen" {
            Confidence::Guessed
        } else {
            Confidence::Certain
        };
        let id = run.id.clone();
        for event in &events {
            self.rt.bus.emit(&AgentEventMsg {
                run_id: id.clone(),
                ts: at.clone(),
                event: event.clone(),
            });
            if let AgentEvent::UserInput { text, mid_turn, .. } = event {
                self.took_input(&id, text, *mid_turn);
                if !*mid_turn {
                    // The turn before may have been cut off, which ends without `TurnEnded`.
                    self.no_activity(&id);
                }
            }
            if let AgentEvent::TurnEnded {
                background_work, ..
            } = event
            {
                self.note_turn_end(&id, *background_work, &at);
                self.no_activity(&id);
                if run.resumed_from.is_some() {
                    self.close_resume_notes(&run, "the resumed run carried on");
                }
                self.queue_used(&id);
                if let Some(me) = self.me() {
                    let id = id.clone();
                    tokio::spawn(async move {
                        me.tell_if_unchecked(&id).await;
                        me.on_turn_end_network(&id).await;
                    });
                }
            }
            let signal = match event {
                AgentEvent::Blocked { kind, .. } => format!(
                    "blocked:{}",
                    serde_json::to_value(kind)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_default()
                ),
                // What the time until it goes on is (`scheduler/took.rs`).
                AgentEvent::TurnEnded {
                    background_work: true,
                    ..
                } => format!("{source}:{name}{IN_BACKGROUND}"),
                _ => format!("{source}:{name}"),
            };
            if run.state == RunState::Queued && !child {
                self.keep_early(&id, event, plan.idle_at_start);
            }
            // A child's question does not stop the run, and no later hook would set it going again.
            let late = adapter.tools_outlive_turns() && is_late(run.state, event);
            let moved = state_after(run.state, event)
                .filter(|_| !child && !late)
                .and_then(|next| self.transition(&id, next, confidence, &signal, None));
            // In an outage only what it gets done says that it is over, not one more try.
            if run.state == RunState::Errored && moved.is_some() && !self.in_outage(&id) {
                self.close_failed_turn(&id);
            }
            if run.state == RunState::Starting
                && moved.as_ref().is_some_and(|r| r.run.state.is_live())
            {
                self.agent_works(&run);
            }
            if matches!(
                event,
                AgentEvent::ToolCall { .. } | AgentEvent::TurnEnded { .. }
            ) {
                let turn_ended = matches!(event, AgentEvent::TurnEnded { .. });
                self.limit_is_over_for(&run, turn_ended);
                self.outage_is_over(&id);
            }
            if moved.is_none() {
                self.touch(&id, Some(signal), None);
            }
            match event {
                AgentEvent::Usage {
                    estimate,
                    cost_usd,
                    ctx_tokens,
                    ctx_window,
                    ctx_pct,
                    ..
                } => {
                    let p = UsageParams {
                        id: id.clone(),
                        cost_is_estimate: Some(*estimate),
                        cost_usd: cost_usd.map(Some),
                        ctx_tokens: ctx_tokens.and_then(|n| i64::try_from(n).ok()).map(Some),
                        ctx_window: ctx_window.and_then(|n| i64::try_from(n).ok()).map(Some),
                        ctx_pct: ctx_pct.map(Some),
                        ..UsageParams::default()
                    };
                    if let Ok(r) = self
                        .store
                        .command_as("system", |c, ctx| c.run_usage(ctx, &p))
                    {
                        self.changed(&r.run);
                    }
                }
                AgentEvent::LimitUsedUp { resets_at } => self.on_limit_reset_known(*resets_at),
                AgentEvent::SessionStarted { session_ref, .. } => {
                    self.started(&id, true);
                    if run.session_ref.as_deref() != Some(session_ref.as_str()) {
                        let _ = self.update(
                            &UpdateRunParams {
                                id: id.clone(),
                                session_ref: Some(Some(session_ref.clone())),
                                ..UpdateRunParams::default()
                            },
                            "system",
                        );
                    }
                }
                AgentEvent::NeedsApproval {
                    request_id, detail, ..
                } => {
                    // Taken over: await_approval returns at once, so no hook carries a decision.
                    let decides = adapter.capabilities().approvals == Approvals::Decide
                        && !self.answers_in_terminal(&run);
                    let body = if decides {
                        detail.clone()
                    } else {
                        format!("{detail}\n\n{ANSWER_IN_TERMINAL}")
                    };
                    self.needs_user(&run, NeedsUser::Permission, body, Some(request_id.clone()));
                }
                _ => {}
            }
            if moved_on(event) {
                self.close_stale_permissions(&id, "answered in the terminal", Some(event));
            }
            match event {
                // The prompt stays on screen while the agent goes on: a card that keys it (#603).
                AgentEvent::Blocked {
                    kind: BlockedKind::Network,
                    detail,
                } => {
                    if let Some(me) = self.me() {
                        let (r, hint) = (run.clone(), detail.clone());
                        tokio::spawn(async move { me.on_network_refused(&r, hint).await });
                    }
                }
                AgentEvent::Blocked {
                    kind: BlockedKind::StartDialog,
                    detail,
                } => self.ask_start_dialog(&run, detail.as_deref().unwrap_or_default()),
                AgentEvent::Error {
                    kind,
                    message,
                    retryable,
                } => {
                    self.on_failed_turn(&run, *kind, message, *retryable);
                }
                AgentEvent::Blocked { .. } => {
                    if let Some(me) = self.me() {
                        let r = run.clone();
                        let cwd = plan.cwd.clone();
                        tokio::spawn(async move { me.at_trust_dialog(&r, &cwd).await });
                    }
                }
                _ => {}
            }
            let Ok(now) = self.get(&id) else { break };
            run = now;
            let session_started = matches!(event, AgentEvent::SessionStarted { .. });
            if session_started && run.state == RunState::Starting && plan.idle_at_start {
                // Launched without a first message (a resumed Captain): no turn starts, so
                // nothing else would move it out of starting before the reaper does.
                self.transition(
                    &id,
                    RunState::Idle,
                    Confidence::Certain,
                    "session_started:no_input",
                    None,
                );
                if let Ok(now) = self.get(&id) {
                    run = now;
                }
            }
            // A run launched with a brief starts working on it at once. What waited for its start
            // is typed once that turn is on and the prompt is free: the first turn of a resumed
            // agent may take an hour, and the message may be there to stop it.
            let has_queued = lock(&self.st).queued.contains_key(&id);
            let turn_on =
                run.state == RunState::Working && matches!(event, AgentEvent::UserInput { .. });
            if session_started || (has_queued && (run.state == RunState::Idle || turn_on)) {
                self.spawn_flush(&id);
            }
        }
        events
    }

    /// Claude shows its trust dialog. In a Captain worktree whose entry was dropped (a definite
    /// "untrusted", which the next start rewrites) the run is stopped and `on_exited` starts it
    /// again; anywhere else, or after [`MAX_TRUST_STARTS`], the person is asked.
    async fn at_trust_dialog(&self, run: &Run, cwd: &str) {
        if lock(&self.st).trust_retries.contains_key(&run.id) {
            return;
        }
        let start = lock(&self.st).requests.get(&run.id).cloned();
        let owned = self.owned_dirs().contains(Path::new(cwd));
        let untrusted = match self.opts.claude_config_home() {
            Some(home) if owned => {
                supervisor::trust::claude_trust(cwd, &home)
                    == supervisor::trust::TrustState::Untrusted
            }
            _ => false,
        };
        let retry = start.filter(|s| s.tries < MAX_TRUST_STARTS && untrusted);
        let Some(start) = retry else {
            self.needs_user(
                run,
                NeedsUser::WorkspaceTrust,
                format!(
                    "Claude is showing its workspace trust dialog in {cwd}. Quoll does not answer it; take over the terminal and choose, or stop the run."
                ),
                None,
            );
            return;
        };
        {
            let mut st = lock(&self.st);
            if st.trust_retries.contains_key(&run.id) {
                return;
            }
            st.trust_retries.insert(run.id.clone(), start);
        }
        tracing::warn!(
            run_id = run.id,
            cwd,
            "run stopped at the trust dialog of its worktree; starting it again"
        );
        self.sup
            .stop(
                &run.id,
                supervisor::StopOptions {
                    force: true,
                    ..supervisor::StopOptions::default()
                },
            )
            .await;
    }

    /// The new start of a run stopped at the trust dialog: it carries on what the stopped run was
    /// given, its queued messages and (a leader) the asks routed to it.
    /// The person answered the trust card of a run held `queued` at the trust check (#342): start
    /// the request again in a new run, as an automatic restart does. False when the run is not
    /// held there (or this daemon no longer has its request), so the answer is passed on instead.
    pub async fn start_again_after_trust(&self, run_id: &str) -> bool {
        let Ok(run) = self.get(run_id) else {
            return false;
        };
        if run.state != RunState::Queued || run.last_signal.as_deref() != Some(BLOCKED_AT_TRUST) {
            return false;
        }
        let (start, queued) = {
            let mut st = lock(&self.st);
            // Taking the request is the claim: a second answer finds nothing to start.
            let Some(start) = st.requests.remove(run_id) else {
                return false;
            };
            st.plans.remove(run_id);
            let queued = st.queued.remove(run_id).unwrap_or_default();
            self.save_unread(&st, run_id);
            (start, queued)
        };
        self.transition(
            run_id,
            RunState::Killed,
            Confidence::Certain,
            RESTARTED_AT_TRUST,
            None,
        );
        let stale = self
            .store
            .query(|c| c.ask_open_stuck_of_run(run_id))
            .unwrap_or_default();
        for a in stale {
            self.dismiss(&a.id, "the run was started again");
        }
        tracing::info!(run_id, "trust card answered; starting the run again");
        self.restart_after_trust(run, start, queued).await;
        true
    }

    pub(super) async fn restart_after_trust(&self, run: Run, start: Request, queued: Vec<Queued>) {
        let carried = queued.len();
        let new_model = start.new_model.then(|| start.req.model.clone());
        let restart = Restart {
            tries: start.tries + 1,
            of: run.id.clone(),
            carry: queued,
        };
        match Box::pin(self.start_run_as(start.req, "system", Some(restart))).await {
            Ok(fresh) => {
                tracing::info!(
                    from = run.id,
                    to = fresh.id,
                    ?new_model,
                    "run started again"
                );
                if run.role == RunRole::Leader {
                    self.reroute_leader(&run.id, &fresh.id);
                }
            }
            Err(e) => {
                if run.role == RunRole::Leader {
                    self.reroute_from_leader(&run.id);
                }
                let lost = if carried == 0 {
                    String::new()
                } else {
                    format!(" {carried} message(s) sent to it were not delivered.")
                };
                let why = &e.body.message;
                let body = new_model.map_or_else(
                    || format!(
                        "Run {} stopped at Claude's trust dialog, and starting it again failed: {why}. Start it again.{lost}",
                        run.id
                    ),
                    |m| format!("{}{lost}", not_started_on(&m, why)),
                );
                self.ask(&run.id, run.task_id.clone(), AskKind::Stuck, body, None);
            }
        }
    }

    /// Probe the screen of runs that have not started a session yet: that is where dialogs appear.
    pub fn on_screen_changed(&self, run_id: &str) {
        self.note_output(run_id);
        let starting = self
            .get(run_id)
            .is_ok_and(|r| r.state == RunState::Starting);
        if !starting {
            self.watch_popups(run_id);
            self.watch_log(run_id);
            return;
        }
        if !lock(&self.st).probing.insert(run_id.to_owned()) {
            return;
        }
        let Some(me) = self.me() else { return };
        let id = run_id.to_owned();
        let delay = self.opts.probe_delay;
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            // Output from here on schedules its own probe.
            lock(&me.st).probing.remove(&id);
            if let Some(probe) = me.sup.probe(&id) {
                me.ingest(&id, &RawSignal::Screen(probe), None);
            }
        });
    }

    fn note_output(&self, run_id: &str) {
        let at = self.rt.clock.now_ms();
        {
            let mut st = lock(&self.st);
            if let Some(prev) = st.last_output.get_mut(run_id)
                && at - prev.1 < 5000
            {
                prev.0 = at;
                return;
            }
            st.last_output.insert(run_id.to_owned(), (at, at));
        }
        self.touch(run_id, None, Some(crate::clock::iso_from_ms(at)));
    }

    /// Whether the last turn ended with background work still running (§6.1). Kept in the run
    /// directory, not in memory, because the reader is the next daemon, after a crash.
    pub(super) fn note_turn_end(&self, run_id: &str, background_work: bool, at: &str) {
        let file = self.sup.run_dir(run_id).join(TURN_FILE);
        let body = serde_json::json!({ "backgroundWork": background_work, "at": at }).to_string();
        if let Err(e) = keep(&file, Some(body.into_bytes()), false) {
            tracing::warn!(run_id, error = %e, "turn state not recorded");
        }
    }

    fn last_turn(&self, run_id: &str) -> Option<Value> {
        let text = std::fs::read_to_string(self.sup.run_dir(run_id).join(TURN_FILE)).ok()?;
        serde_json::from_str(&text).ok()
    }

    pub fn had_background_work(&self, run_id: &str) -> bool {
        self.last_turn(run_id)
            .and_then(|v| v.get("backgroundWork").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    /// When the run's last turn ended, as the run directory has it.
    pub(super) fn last_turn_end(&self, run_id: &str) -> Option<String> {
        let v = self.last_turn(run_id)?;
        v.get("at").and_then(Value::as_str).map(str::to_owned)
    }
}
