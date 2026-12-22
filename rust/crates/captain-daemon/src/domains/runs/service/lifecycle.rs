//! A run's exit, messages to it, and stopping it.

use captain_adapters::{LaunchKind, MessageSource, Origin, RunContext, ScreenProbe};
use captain_core::{Ask, AskKind, Confidence, Run, RunRole, RunState};
use captain_protocol::CaptainError;

use crate::run_control::{SendOutcome, StopOptions};
use crate::supervisor::{self, DeliverResult, ExitInfo};

use super::early_exit::ENDED_AT_START;

/// How long a message queued during a start waits for Claude's input prompt to appear.
const PROMPT_AFTER_START: std::time::Duration = std::time::Duration::from_secs(30);

use super::{
    NOT_DELIVERED, NeedsUser, Queued, RESTARTED_AT_TRUST, RESTARTED_ON_MODEL, Runs, agent_state,
    conflict, lock, uuid_v4,
};

impl Runs {
    // ---- exit --------------------------------------------------------------------------------

    pub fn on_exited(&self, run_id: &str, info: ExitInfo) {
        // Died before start_run recorded the spawn: queued → exited is not a legal step.
        let was = self.get(run_id).ok().map(|r| r.state);
        let queued_row = was == Some(RunState::Queued);
        {
            let mut st = lock(&self.st);
            if st.plans.contains_key(run_id) && queued_row {
                st.early_exits.insert(run_id.to_owned(), info);
                return;
            }
        }
        self.started(run_id, false);
        let (resuming, queued, retry, finished) = {
            let mut st = lock(&self.st);
            st.last_output.remove(run_id);
            st.probing.remove(run_id);
            st.plans.remove(run_id);
            st.requests.remove(run_id);
            st.stopping.remove(run_id);
            (
                st.resuming.remove(run_id),
                st.queued.remove(run_id).unwrap_or_default(),
                st.trust_retries.remove(run_id),
                st.finishing.remove(run_id),
            )
        };
        if let Ok(run) = self.get(run_id)
            && let Ok(a) = self.adapter(&run.adapter)
        {
            a.forget(run_id);
        }
        // A planned stop (SIGTERM, `capi daemon restart`, an upgrade) must be no lossier than a
        // crash (§7.5): the row stays as it was, so the next daemon's reconcile marks it
        // interrupted and resumes it. Ended here as `killed`, nothing ever did (#246). A run that
        // was being stopped because its work is done ends normally.
        if lock(&self.st).shutdown_stops.remove(run_id) && !finished {
            tracing::info!(run_id, "run left for the next daemon to resume");
            return;
        }
        self.close_stale_permissions(run_id, "the run ended", None);
        // "This run is stuck" means nothing once it has ended; left open it would sit in Needs
        // you for good (#149). Nor does a message it could not be given (12/17), nor a question
        // the run itself asked: an answer is only ever sent to that run (desktop dogfood #638). A
        // run started again in its place (trust, failed resume) may still want its answers.
        let own = format!("run:{run_id}");
        // `resuming` stays set after a resume that worked: only an early end is a failed one.
        let failed_resume = resuming
            .filter(|(deadline, _)| !info.stopped_by_us && self.rt.clock.now_ms() < *deadline);
        let replaced = retry.is_some() || failed_resume.is_some();
        let stale: Vec<Ask> = self
            .store
            .query(|c| {
                let mut v = c.ask_open_stuck_of_run(run_id)?;
                v.extend(c.ask_open_of_run(run_id)?.into_iter().filter(|a| {
                    a.kind == AskKind::Question
                        && (a.body.starts_with(NOT_DELIVERED) || (a.author == own && !replaced))
                }));
                Ok(v)
            })
            .unwrap_or_default();
        for a in stale {
            self.dismiss(&a.id, "the run ended");
        }
        // Still in Claude's own input queue when it ended, or never handed to it: the person's
        // words would be lost (#651). A run started in its place gets them.
        let mut waiting: Vec<Queued> = lock(&self.st)
            .unread
            .remove(run_id)
            .unwrap_or_default()
            .into_iter()
            .map(|(text, _)| Queued {
                text,
                msg_id: uuid_v4(),
                origin: Origin::User,
            })
            .collect();
        waiting.extend(queued);
        if !replaced {
            self.hand_back(run_id, std::mem::take(&mut waiting));
        }
        // A leader started again keeps its asks: restart_after_trust moves them to the new run.
        if retry.is_none() {
            self.reroute_from_leader(run_id);
        }
        // A long-lived headless run exits 1 after its stdin closes; that is a normal end.
        let to = if info.stopped_by_us && !finished {
            RunState::Killed
        } else {
            RunState::Exited
        };
        // Before its first turn, and nothing starts it again.
        let at_start =
            was == Some(RunState::Starting) && !info.stopped_by_us && !finished && !replaced;
        // The reason stays on the run row and in run.ended (12/17: "killed (exit 143)", no why).
        let signal = match &retry {
            None if at_start => ENDED_AT_START,
            None => "process:exit",
            Some(r) if r.new_model => RESTARTED_ON_MODEL,
            Some(_) => RESTARTED_AT_TRUST,
        };
        self.transition(
            run_id,
            to,
            Confidence::Certain,
            signal,
            Some(info.exit_code.map(i64::from)),
        );
        let Some(me) = self.me() else { return };
        let Ok(run) = self.get(run_id) else { return };
        if at_start {
            self.on_early_exit(&run, info);
        }
        if let Some(start) = retry {
            tokio::spawn(async move { me.restart_after_trust(run, start, waiting).await });
        } else if let Some((_, brief)) = failed_resume {
            tokio::spawn(async move { me.resume_failed(run, brief, waiting).await });
        }
    }

    // ---- messages ----------------------------------------------------------------------------

    pub async fn send_to_run(
        &self,
        r: &str,
        text: &str,
        origin: Origin,
    ) -> Result<SendOutcome, CaptainError> {
        let run = self.get(r)?;
        if !run.state.is_live() && run.state != RunState::Queued {
            return Err(conflict(format!("run {} is {}", run.id, run.state)));
        }
        let msg_id = uuid_v4();
        tracing::info!(run_id = run.id, ?origin, msg_id, "send");
        let headless_starting = run.state == RunState::Starting
            && self
                .plan_of(&run.id)
                .is_some_and(|p| p.kind == LaunchKind::Headless);
        // While the person has the terminal, automatic messages wait for the hand-back (§6.2);
        // the person's own still go, as anything they type there would.
        // Behind words of the person's that still wait for the terminal, theirs keep their order.
        let held = held_for_takeover(run.taken_over, origin)
            || (origin == Origin::User && lock(&self.st).holding.contains(&run.id));
        if held
            || (matches!(run.state, RunState::Queued | RunState::Starting) && !headless_starting)
        {
            // Before the session there is no inbox: SessionStart flushes. A held message waits for
            // the hand-back, which flushes too.
            lock(&self.st)
                .queued
                .entry(run.id.clone())
                .or_default()
                .push(Queued {
                    text: text.to_owned(),
                    msg_id,
                    origin,
                });
            return Ok(SendOutcome::Queued);
        }
        Ok(self.deliver(&run, text, &msg_id, origin).await)
    }

    /// Only the person's own messages may reach the agent as the person (#132): the adapter types
    /// them into the terminal. Everything else goes where the agent sees it as relayed, and never
    /// falls back to typing, which would let Captain or another agent speak as the person.
    async fn deliver(&self, run: &Run, text: &str, msg_id: &str, origin: Origin) -> SendOutcome {
        let (Ok(adapter), Some(plan)) = (self.adapter(&run.adapter), self.plan_of(&run.id)) else {
            return SendOutcome::AskedUser;
        };
        let from = if origin == Origin::User {
            MessageSource::User
        } else {
            MessageSource::Relay
        };
        let ctx = RunContext {
            run_id: &run.id,
            state: agent_state(run.state),
            plan: &plan,
        };
        let actions = adapter.send(&ctx, text, msg_id, from).unwrap_or_default();
        let at_prompt = |s: &ScreenProbe| adapter.is_at_input_prompt(s);
        let aside = origin == Origin::User && self.set_draft_aside(&run.id, &adapter).await;
        for action in &actions {
            if self.sup.deliver(&run.id, action, &at_prompt).await == DeliverResult::Delivered {
                tracing::info!(run_id = run.id, msg_id, "delivered");
                if origin == Origin::User
                    && matches!(run.state, RunState::Working | RunState::WaitingPermission)
                {
                    lock(&self.st)
                        .unread
                        .entry(run.id.clone())
                        .or_default()
                        .push((text.to_owned(), false));
                }
                if aside {
                    self.bring_draft_back(&run.id, &adapter).await;
                }
                return SendOutcome::Delivered;
            }
        }
        if self.ending(&run.id) {
            return self.undelivered_at_end(run, text, origin).await;
        }
        if origin == Origin::User && plan.kind != LaunchKind::Headless {
            let m = Queued {
                text: text.to_owned(),
                msg_id: msg_id.to_owned(),
                origin,
            };
            self.hold(&run.id, m, aside);
            return SendOutcome::Queued;
        }
        let short: String = text.chars().take(200).collect();
        self.needs_user(
            run,
            NeedsUser::MessageNotDelivered,
            format!("{NOT_DELIVERED} (the agent was not at an empty prompt): {short}"),
            None,
        );
        SendOutcome::AskedUser
    }

    pub fn is_stopping(&self, run_id: &str) -> bool {
        lock(&self.st).stopping.contains(run_id)
    }

    /// The run ended, or is being ended because its work is done, while the message waited for its
    /// prompt.
    fn ending(&self, run_id: &str) -> bool {
        // The supervisor lets go of a process a moment before its end is on the row.
        lock(&self.st).finishing.contains(run_id)
            || !self.sup.has(run_id)
            || self.get(run_id).map_or(true, |r| !r.state.is_live())
    }

    /// Messages of a run that ended, or never started, before it got them, with none in its place.
    pub(super) fn hand_back(&self, run_id: &str, waiting: Vec<Queued>) {
        if waiting.is_empty() {
            return;
        }
        if let (Some(me), Ok(run)) = (self.me(), self.get(run_id)) {
            tokio::spawn(async move {
                for m in waiting {
                    me.undelivered_at_end(&run, &m.text, m.origin).await;
                }
            });
        }
    }

    pub(super) fn take_queued(&self, run_id: &str) -> Vec<Queued> {
        lock(&self.st).queued.remove(run_id).unwrap_or_default()
    }

    /// A message the run ended before taking (desktop dogfood #632: sent as the verifier passed and
    /// the worker was told to exit). A card asking to retry a run that is gone made no sense; the
    /// person's words go to Captain, who can reopen the work. Automatic messages had only that run
    /// to talk to.
    pub(super) async fn undelivered_at_end(
        &self,
        run: &Run,
        text: &str,
        origin: Origin,
    ) -> SendOutcome {
        tracing::info!(
            run_id = run.id,
            ?origin,
            "the run ended before a message reached it"
        );
        if origin != Origin::User || run.role == RunRole::Captain {
            return SendOutcome::AskedUser;
        }
        let title = run
            .task_id
            .as_deref()
            .and_then(|t| self.store.query(|c| c.task_get(t)).ok())
            .map_or_else(String::new, |t| format!(" of \"{}\"", t.task.task.title));
        let note = format!(
            "The person wrote this to the {}{title}, but the run ended before it reached it:\n\n{text}",
            run.role.as_str()
        );
        if let Err(e) = self.rt.run_control().relay_to_captain(&note).await {
            tracing::warn!(run_id = run.id, error = %e, "could not pass an undelivered message to Captain");
        }
        SendOutcome::AskedUser
    }

    /// A prompt the agent submitted. Between turns it starts a turn: the person's messages in it
    /// reached the agent. Mid-turn Claude only queued it, and fired the hook at once (Mac mini r4,
    /// #651): it is taken once that turn ends, when Claude uses its queue.
    pub(super) fn took_input(&self, run_id: &str, prompt: &str, mid_turn: bool) {
        let mut st = lock(&self.st);
        if let Some(v) = st.unread.get_mut(run_id) {
            for (m, queued) in v.iter_mut() {
                if prompt.contains(m.trim()) {
                    *queued = true;
                }
            }
            if !mid_turn {
                v.retain(|(_, queued)| !queued);
            }
            if v.is_empty() {
                st.unread.remove(run_id);
            }
        }
    }

    /// A turn ended: what Claude had queued is used now.
    pub(super) fn queue_used(&self, run_id: &str) {
        let mut st = lock(&self.st);
        if let Some(v) = st.unread.get_mut(run_id) {
            v.retain(|(_, queued)| !queued);
            if v.is_empty() {
                st.unread.remove(run_id);
            }
        }
    }

    pub(super) fn spawn_flush(&self, run_id: &str) {
        if let Some(me) = self.me() {
            let id = run_id.to_owned();
            tokio::spawn(async move { me.flush_queued(&id).await });
        }
    }

    pub(super) async fn flush_queued(&self, run_id: &str) {
        let typed = {
            let st = lock(&self.st);
            let Some(q) = st.queued.get(run_id) else {
                return;
            };
            let Ok(now) = self.get(run_id) else { return };
            // Only the person's messages are typed, so only they need the empty prompt.
            let typed = st
                .plans
                .get(run_id)
                .is_some_and(|p| p.kind != LaunchKind::Headless)
                && q.iter().any(|m| m.origin == Origin::User);
            if typed && now.state == RunState::Starting {
                return;
            }
            typed.then_some(now)
        };
        // SessionStart comes well before Claude draws its prompt. Given up on after a short
        // wait, the person's words went to the inbox, which Claude frames as another session's
        // (Mac mini 12/21): wait for the prompt as long as a start takes.
        if let Some(now) = typed
            && let Ok(adapter) = self.adapter(&now.adapter)
        {
            let at_prompt = |s: &ScreenProbe| adapter.is_at_input_prompt(s);
            self.sup
                .wait_for_prompt(run_id, &at_prompt, PROMPT_AFTER_START)
                .await;
        }
        let q = {
            let mut st = lock(&self.st);
            let Ok(now) = self.get(run_id) else { return };
            let all = st.queued.remove(run_id).unwrap_or_default();
            let (go, wait) = split_held(all, now.taken_over);
            if !wait.is_empty() {
                st.queued.insert(run_id.to_owned(), wait);
            }
            go
        };
        for m in q {
            let Ok(run) = self.get(run_id) else { return };
            if !run.state.is_live() {
                return;
            }
            self.deliver(&run, &m.text, &m.msg_id, m.origin).await;
        }
    }

    /// Interrupt a headless run's turn: Claude ends it with a result that carries the session's
    /// cost so far, which a plain stop (stdin closed) never reports. True when the interrupt
    /// was delivered.
    pub async fn interrupt_run(&self, r: &str) -> Result<bool, CaptainError> {
        let run = self.get(r)?;
        let (adapter, Some(plan)) = (self.adapter(&run.adapter)?, self.plan_of(&run.id)) else {
            return Ok(false);
        };
        let ctx = RunContext {
            run_id: &run.id,
            state: agent_state(run.state),
            plan: &plan,
        };
        let Some(action) = adapter.interrupt(&ctx) else {
            return Ok(false);
        };
        let at_prompt = |s: &ScreenProbe| adapter.is_at_input_prompt(s);
        Ok(self.sup.deliver(&run.id, &action, &at_prompt).await == DeliverResult::Delivered)
    }

    // ---- stop --------------------------------------------------------------------------------

    /// The person asked to stop this run (`run.stop` as the user).
    pub fn note_stopped_by_person(&self, run_id: &str) {
        lock(&self.st).stopped_by_person.insert(run_id.to_owned());
    }

    /// True once for a run the person stopped.
    pub fn take_stopped_by_person(&self, run_id: &str) -> bool {
        lock(&self.st).stopped_by_person.remove(run_id)
    }

    /// `finished`: the daemon ends a run whose work is done, so it reads as a normal end.
    pub async fn stop_run(&self, r: &str, opts: StopOptions) -> Result<Run, CaptainError> {
        let run = self.get(r)?;
        if run.state == RunState::Queued {
            self.transition(
                &run.id,
                RunState::Killed,
                Confidence::Certain,
                "user:stop",
                None,
            );
            self.hand_back(&run.id, self.take_queued(&run.id));
            return self.get(&run.id);
        }
        if run.state.is_terminal() {
            return Ok(run);
        }
        {
            let mut st = lock(&self.st);
            st.stopping.insert(run.id.clone());
            if opts.finished {
                st.finishing.insert(run.id.clone());
            }
        }
        let adapter = self.adapter(&run.adapter)?;
        let exit_actions = self.plan_of(&run.id).map_or_else(Vec::new, |plan| {
            adapter.exit(&RunContext {
                run_id: &run.id,
                state: agent_state(run.state),
                plan: &plan,
            })
        });
        let at_prompt = |s: &ScreenProbe| adapter.is_at_input_prompt(s);
        self.sup
            .stop(
                &run.id,
                supervisor::StopOptions {
                    force: opts.force,
                    exit_actions,
                    at_prompt: Some(&at_prompt),
                },
            )
            .await;
        // Another stop of the same run may be recording its end just now: the supervisor has let
        // go of it, but the row still reads live, and a resume right after was refused.
        for _ in 0..100 {
            if self.get(&run.id)?.state.is_terminal() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        self.get(&run.id)
    }
}

/// An automatic message (anything the person did not send) waits while the run is taken over.
fn held_for_takeover(taken_over: bool, origin: Origin) -> bool {
    taken_over && origin != Origin::User
}

/// Queued messages to deliver now, and those that keep waiting for the hand-back, each in order.
fn split_held(all: Vec<Queued>, taken_over: bool) -> (Vec<Queued>, Vec<Queued>) {
    all.into_iter()
        .partition(|m| !held_for_takeover(taken_over, m.origin))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn q(text: &str, origin: Origin) -> Queued {
        Queued {
            text: text.to_owned(),
            msg_id: text.to_owned(),
            origin,
        }
    }

    fn texts(v: &[Queued]) -> Vec<&str> {
        v.iter().map(|m| m.text.as_str()).collect()
    }

    #[test]
    fn only_the_persons_messages_go_while_taken_over() {
        assert!(!held_for_takeover(true, Origin::User));
        for o in [Origin::Agent, Origin::System, Origin::CaptainSay] {
            assert!(held_for_takeover(true, o));
            assert!(!held_for_takeover(false, o));
        }
        let all = vec![
            q("relay 1", Origin::Agent),
            q("mine", Origin::User),
            q("wake", Origin::System),
            q("relay 2", Origin::CaptainSay),
        ];
        let (go, wait) = split_held(all.clone(), true);
        assert_eq!(texts(&go), ["mine"]);
        assert_eq!(texts(&wait), ["relay 1", "wake", "relay 2"]);
        let (go, wait) = split_held(all, false);
        assert_eq!(texts(&go), ["relay 1", "mine", "wake", "relay 2"]);
        assert!(wait.is_empty());
    }
}
