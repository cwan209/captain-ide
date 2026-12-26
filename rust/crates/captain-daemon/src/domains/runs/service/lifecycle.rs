//! A run's exit, messages to it, and stopping it.

use captain_adapters::{LaunchKind, MessageSource, Origin, RunContext, ScreenProbe};
use captain_core::{Ask, AskKind, Confidence, Run, RunRole, RunState};
use captain_protocol::{AskReason, CaptainError};

use crate::run_control::{SendOutcome, StopOptions};
use crate::runtime::Phase;
use crate::supervisor::{self, DeliverResult, ExitInfo};

use super::early_exit::ENDED_AT_START;
use super::resume_again::After;

/// How long a message queued during a start waits for Claude's input prompt to appear.
const PROMPT_AFTER_START: std::time::Duration = std::time::Duration::from_secs(30);

use super::{
    NOT_DELIVERED, NeedsUser, Queued, RESTARTED_AT_TRUST, RESTARTED_ON_MODEL, Runs,
    STOPPED_BY_PERSON, agent_state, conflict, lock, uuid_v4,
};

impl Runs {
    // ---- exit --------------------------------------------------------------------------------

    /// The asks nobody waits for once `run_id` has ended; `replaced`: another run goes on for it. A
    /// question it did not wait for outlives it: `asks/goes_on.rs` finds who hears the answer. Not in
    /// an eval, whose versions are compared as they were made.
    fn moot_asks(&self, run_id: &str, replaced: bool) -> Result<Vec<Ask>, CaptainError> {
        self.store.query(|c| {
            let in_eval = c.run_get(run_id)?.run.trial_id.is_some();
            let mut v = c.ask_open_stuck_of_run(run_id)?;
            // Its questions from before a daemon restart too: they have the old run's id.
            for id in c.run_and_before(run_id)? {
                let own = format!("run:{id}");
                v.extend(c.ask_open_of_run(&id)?.into_iter().filter(|a| {
                    let unread = id == run_id && a.is_card(AskReason::NotDelivered, NOT_DELIVERED);
                    let waits = a.author == own && (in_eval || a.goes_on_with.is_none());
                    a.kind == AskKind::Question && (unread || (waits && !replaced))
                }));
            }
            Ok(v)
        })
    }

    pub fn on_exited(&self, run_id: &str, info: ExitInfo) {
        // Died before start_run recorded the spawn: queued → exited is not a legal step.
        let row = self.get(run_id).ok();
        let was = row.as_ref().map(|r| r.state);
        let queued_row = was == Some(RunState::Queued);
        {
            let mut st = lock(&self.st);
            if st.plans.contains_key(run_id) && queued_row {
                st.early_exits.insert(run_id.to_owned(), info);
                return;
            }
        }
        self.started(run_id, false);
        let left = self.leave_for_next(run_id);
        let (resuming, queued, retry, finished) = {
            let mut st = lock(&self.st);
            if !left && row.is_some_and(|r| r.role == RunRole::Captain) {
                st.left_for_captain.insert(run_id.to_owned());
            }
            st.last_output.remove(run_id);
            st.probing.remove(run_id);
            st.typing.remove(run_id);
            st.claude_pids.remove(run_id);
            st.plans.remove(run_id);
            st.requests.remove(run_id);
            st.written.forget(run_id);
            st.stopping.remove(run_id);
            (
                st.resuming.remove(run_id),
                st.queued.remove(run_id).unwrap_or_default(),
                st.trust_retries.remove(run_id),
                st.finishing.remove(run_id),
            )
        };
        lock(&self.activities).remove(run_id);
        if let Ok(run) = self.get(run_id)
            && let Ok(a) = self.adapter(&run.adapter)
        {
            a.forget(run_id);
        }
        // A planned stop (SIGTERM, `capi daemon restart`, an upgrade) must be no lossier than a
        // crash (§7.5): the row stays as it was, so the next daemon's reconcile marks it
        // interrupted and resumes it. Ended here as `killed`, nothing ever did (#246). A run that
        // was being stopped because its work is done ends normally.
        if left {
            tracing::info!(run_id, "run left for the next daemon to resume");
            return;
        }
        self.close_stale_permissions(run_id, "the run ended", None);
        // "This run is stuck" means nothing once it has ended; left open it would sit in Needs
        // you for good (#149). Nor does a message it could not be given (12/17), nor a question
        // the run itself asked: an answer is only ever sent to that run (desktop dogfood #638). A
        // run started again in its place (trust, failed resume) may still want its answers.
        // `resuming` stays set after a resume that worked: only an early end is a failed one.
        let after_resume = self.after_resume(self.get(run_id).ok().as_ref(), resuming, &info);
        let replaced = retry.is_some() || after_resume.is_some();
        let stale = self.moot_asks(run_id, replaced).unwrap_or_default();
        for a in stale {
            self.dismiss(&a.id, "the run ended");
        }
        // Still in Claude's own input queue when it ended, or never handed to it: the person's
        // words would be lost (#651). A run started in its place gets them.
        let mut waiting = self.take_unread(run_id);
        waiting.extend(queued);
        // Captain's domain reads it next (`captain/service/unanswered.rs`).
        if self.get(run_id).is_ok_and(|r| r.role != RunRole::Captain) {
            self.passed_on(run_id);
        }
        if !replaced {
            // Whoever stopped the run knows what it was told; a crash is news to them.
            if info.stopped_by_us {
                waiting.retain(|m| m.origin == Origin::User);
            }
            self.hand_back(run_id, std::mem::take(&mut waiting));
        }
        // A leader started again keeps its asks: whoever starts it moves them to the new run.
        if retry.is_none() && !matches!(after_resume, Some(After::Same(..))) {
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
            None if to == RunState::Killed && self.stopped_by_person(run_id) => STOPPED_BY_PERSON,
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
        } else if let Some(after) = after_resume {
            tokio::spawn(async move { me.go_on_after(run, after, waiting).await });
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
        let m = Queued {
            text: text.to_owned(),
            msg_id,
            origin,
        };
        let headless_starting = run.state == RunState::Starting
            && self
                .plan_of(&run.id)
                .is_some_and(|p| p.kind == LaunchKind::Headless);
        // While the person has the terminal, automatic messages wait for the hand-back (§6.2);
        // the person's own still go, as anything they type there would.
        let held = held_for_takeover(run.taken_over, origin);
        if held
            || (matches!(run.state, RunState::Queued | RunState::Starting) && !headless_starting)
        {
            // Before the session there is no inbox: SessionStart flushes. A held message waits for
            // the hand-back, which flushes too.
            self.queue(&run.id, vec![m]);
            return Ok(SendOutcome::Queued);
        }
        if origin == Origin::User && self.queued_behind(&run.id, &m) {
            self.spawn_flush(&run.id);
            return Ok(SendOutcome::Queued);
        }
        Ok(self.deliver(&run, m).await)
    }

    /// Whether the person's message now waits behind earlier words of theirs that have not reached
    /// the agent yet: sent directly, a third message overtook the second while Claude was drawing
    /// its first prompt (exploratory I105, 12/24).
    fn queued_behind(&self, run_id: &str, m: &Queued) -> bool {
        let mut st = lock(&self.st);
        let waiting = st.holding.contains(run_id)
            || st.flushing.contains(run_id)
            || st
                .queued
                .get(run_id)
                .is_some_and(|q| q.iter().any(|m| m.origin == Origin::User));
        if waiting {
            st.queued
                .entry(run_id.to_owned())
                .or_default()
                .push(m.clone());
            self.save_unread(&st, run_id);
        }
        waiting
    }

    /// Only the person's own messages may reach the agent as the person (#132): the adapter types
    /// them into the terminal. Everything else goes where the agent sees it as relayed, and never
    /// falls back to typing, which would let Captain or another agent speak as the person.
    async fn deliver(&self, run: &Run, m: Queued) -> SendOutcome {
        let msg_id = m.msg_id.clone();
        let outcome = self.deliver_now(run, m).await;
        self.answered(&msg_id);
        outcome
    }

    async fn deliver_now(&self, run: &Run, m: Queued) -> SendOutcome {
        let (Ok(adapter), Some(plan)) = (self.adapter(&run.adapter), self.plan_of(&run.id)) else {
            if run.role == RunRole::Captain && m.origin == Origin::User {
                // Its process is gone and the row does not say so yet, for long when the disk is
                // full (exploratory round 121, 12/24). As below: the next session gets it.
                self.leave_with(&run.id, m);
                return SendOutcome::Queued;
            }
            self.sent(&run.id, &m.msg_id, false);
            return SendOutcome::AskedUser;
        };
        let (text, msg_id, origin) = (m.text.as_str(), m.msg_id.as_str(), m.origin);
        let busy = matches!(run.state, RunState::Working | RunState::WaitingPermission);
        {
            let mut st = lock(&self.st);
            if run.role == RunRole::Captain {
                st.written.given(&run.id, origin, text);
            }
            self.sending(&mut st, &run.id, &m, busy);
            self.save_unread(&st, &run.id);
        }
        self.not_answered_yet(run, &m);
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
        let mut last_typed = if origin == Origin::User {
            Some(self.one_at_a_time(&run.id).await)
        } else {
            None
        };
        // Words sent just before that found no prompt while this one waited for its turn.
        let behind = origin == Origin::User
            && plan.kind != LaunchKind::Headless
            && self.earlier_waits(&run.id, &m);
        let actions = if behind { Vec::new() } else { actions };
        let aside =
            origin == Origin::User && !behind && self.set_draft_aside(&run.id, &adapter).await;
        for action in &actions {
            if self.sup.deliver(&run.id, action, &at_prompt).await == DeliverResult::Delivered {
                tracing::info!(run_id = run.id, msg_id, "delivered");
                self.sent(&run.id, msg_id, true);
                if let Some(last) = &mut last_typed {
                    **last = Some(msg_id.to_owned());
                }
                if aside {
                    self.bring_draft_back(&run.id, &adapter).await;
                }
                return SendOutcome::Delivered;
            }
        }
        // It stays on disk for the next daemon.
        if self.rt.shutdown.is_cancelled() {
            return SendOutcome::Queued;
        }
        let ending = self.ending(&run.id);
        // Captain's domain finds it in the run's directory, and gives it to the next session.
        if ending && run.role == RunRole::Captain && origin == Origin::User {
            return SendOutcome::Queued;
        }
        self.sent(&run.id, msg_id, false);
        if ending {
            drop(last_typed);
            return self.undelivered_at_end(run, text, origin).await;
        }
        if origin == Origin::User && plan.kind != LaunchKind::Headless {
            // Before the next one gets its turn to type (`last_typed`), which looks for it.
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
    pub(super) fn hand_back(&self, run_id: &str, mut waiting: Vec<Queued>) {
        // Before the run reads as ended: the person may let it go on right after.
        waiting.retain(|m| !self.keep_for_go_on(run_id, &m.text, m.origin));
        if waiting.is_empty() {
            return;
        }
        if let (Some(me), Ok(run)) = (self.me(), self.get(run_id)) {
            tokio::spawn(async move {
                let mut phase = me.rt.watch_phase();
                let _ = phase.wait_for(|p| *p != Phase::Starting).await;
                for m in waiting {
                    if m.origin == Origin::Agent {
                        me.tell_captain(&run, "This message was sent to", &m.text)
                            .await;
                    } else {
                        me.undelivered_at_end(&run, &m.text, m.origin).await;
                    }
                }
            });
        }
    }

    pub(super) fn take_queued(&self, run_id: &str) -> Vec<Queued> {
        let mut st = lock(&self.st);
        let q = st.queued.remove(run_id).unwrap_or_default();
        self.save_unread(&st, run_id);
        q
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
        if origin == Origin::User && !self.keep_for_go_on(&run.id, text, origin) {
            self.tell_captain(run, "The person wrote this to", text)
                .await;
        }
        SendOutcome::AskedUser
    }

    /// Captain can reopen the work, or say it again to the run that follows.
    async fn tell_captain(&self, run: &Run, what: &str, text: &str) {
        if run.role == RunRole::Captain {
            return;
        }
        let title = run
            .task_id
            .as_deref()
            .and_then(|t| self.store.query(|c| c.task_get(t)).ok())
            .map_or_else(String::new, |t| format!(" of \"{}\"", t.task.task.title));
        let note = format!(
            "{what} the {}{title}, but the run ended before it reached it:\n\n{text}",
            run.role.as_str()
        );
        if let Err(e) = self.rt.run_control().relay_to_captain(&note).await {
            tracing::warn!(run_id = run.id, error = %e, "could not pass an undelivered message to Quoll");
        }
    }

    pub(super) fn spawn_flush(&self, run_id: &str) {
        if let Some(me) = self.me() {
            let id = run_id.to_owned();
            tokio::spawn(async move { me.flush_queued(&id).await });
        }
    }

    /// Give the run what waits for it, also what comes in meanwhile. One flush at a time.
    pub(super) async fn flush_queued(&self, run_id: &str) {
        if !lock(&self.st).queued.contains_key(run_id) {
            return;
        }
        // Read before the lock is taken (`store.rs` says why).
        let Ok(now) = self.get(run_id) else { return };
        let typed = {
            let mut st = lock(&self.st);
            let Some(q) = st.queued.get(run_id) else {
                return;
            };
            // Only the person's messages are typed, so only they need the empty prompt.
            let typed = st
                .plans
                .get(run_id)
                .is_some_and(|p| p.kind != LaunchKind::Headless)
                && q.iter().any(|m| m.origin == Origin::User);
            if typed && (now.state == RunState::Starting || st.holding.contains(run_id)) {
                return;
            }
            if !st.flushing.insert(run_id.to_owned()) {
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
        while let Some(go) = self.next_to_flush(run_id) {
            if !self.flush_these(run_id, go).await {
                lock(&self.st).flushing.remove(run_id);
                return;
            }
        }
    }

    /// `None` when nothing may go now, and then the flush is over: under one lock, so a message
    /// queued at that moment starts its own.
    fn next_to_flush(&self, run_id: &str) -> Option<Vec<Queued>> {
        // Read before the lock is taken (`store.rs` says why).
        let now = self.get(run_id).ok();
        let taken_over = now.as_ref().is_some_and(|r| r.taken_over);
        let go = self.take_to_flush(run_id, now);
        // Given back between the two, the run had its own flush turned away by this one.
        if go.is_none() && taken_over && self.get(run_id).is_ok_and(|r| !r.taken_over) {
            self.spawn_flush(run_id);
        }
        go
    }

    fn take_to_flush(&self, run_id: &str, now: Option<Run>) -> Option<Vec<Queued>> {
        let mut st = lock(&self.st);
        // Words that found no prompt wait for it in `drafts.rs`, which flushes again.
        let Some(now) = now.filter(|_| !st.holding.contains(run_id)) else {
            st.flushing.remove(run_id);
            return None;
        };
        let all = st.queued.remove(run_id).unwrap_or_default();
        let (go, wait) = split_held(all, now.taken_over);
        if !wait.is_empty() {
            st.queued.insert(run_id.to_owned(), wait);
        }
        if go.is_empty() {
            st.flushing.remove(run_id);
        }
        for m in &go {
            self.sending(&mut st, run_id, m, false);
        }
        self.save_unread(&st, run_id);
        (!go.is_empty()).then_some(go)
    }

    /// False when the run is over.
    async fn flush_these(&self, run_id: &str, q: Vec<Queued>) -> bool {
        let mut q = q.into_iter();
        while let Some(m) = q.next() {
            let Ok(run) = self.get(run_id) else {
                return false;
            };
            if !run.state.is_live() {
                if !self.rt.shutdown.is_cancelled() {
                    self.hand_back(run_id, std::iter::once(m).chain(q).collect());
                }
                return false;
            }
            self.deliver(&run, m).await;
        }
        true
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

    /// `finished`: the daemon ends a run whose work is done, so it reads as a normal end.
    pub async fn stop_run(&self, r: &str, opts: StopOptions) -> Result<Run, CaptainError> {
        let run = self.get(r)?;
        if run.state == RunState::Queued {
            let signal = if self.stopped_by_person(&run.id) {
                STOPPED_BY_PERSON
            } else {
                "user:stop"
            };
            self.transition(&run.id, RunState::Killed, Confidence::Certain, signal, None);
            let mut waiting = self.take_queued(&run.id);
            waiting.retain(|m| m.origin == Origin::User);
            self.hand_back(&run.id, waiting);
            // Its process may be there already, with the row not saying so yet. Its start ends it
            // too, but only later: the run read as stopped while its agent worked on (CI, 12/25).
            let force = supervisor::StopOptions {
                force: true,
                ..supervisor::StopOptions::default()
            };
            self.sup.stop(&run.id, force).await;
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
