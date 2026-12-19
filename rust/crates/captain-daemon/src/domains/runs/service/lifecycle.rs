//! A run's exit, messages to it, and stopping it.

use std::sync::Arc;

use captain_adapters::{LaunchKind, MessageSource, Origin, RunContext, ScreenProbe};
use captain_core::{Ask, AskKind, Confidence, Run, RunState};
use captain_protocol::CaptainError;

use crate::run_control::{SendOutcome, StopOptions};
use crate::supervisor::{self, DeliverResult, ExitInfo};

use super::{
    NOT_DELIVERED, NeedsUser, Queued, RESTARTED_AT_TRUST, Runs, agent_state, conflict, lock,
    uuid_v4,
};

impl Runs {
    // ---- exit --------------------------------------------------------------------------------

    pub fn on_exited(&self, run_id: &str, info: ExitInfo) {
        // Died before start_run recorded the spawn: queued → exited is not a legal step.
        let queued_row = self.get(run_id).is_ok_and(|r| r.state == RunState::Queued);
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
        // you for good (#149). Nor does a message it could not be given (12/17).
        let stale: Vec<Ask> =
            self.store
                .query(|c| {
                    let mut v = c.ask_open_stuck_of_run(run_id)?;
                    v.extend(c.ask_open_of_run(run_id)?.into_iter().filter(|a| {
                        a.kind == AskKind::Question && a.body.starts_with(NOT_DELIVERED)
                    }));
                    Ok(v)
                })
                .unwrap_or_default();
        for a in stale {
            self.dismiss(&a.id, "the run ended");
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
        // The reason stays on the run row and in run.ended (12/17: "killed (exit 143)", no why).
        let signal = if retry.is_none() {
            "process:exit"
        } else {
            RESTARTED_AT_TRUST
        };
        self.transition(
            run_id,
            to,
            Confidence::Certain,
            signal,
            Some(info.exit_code.map(i64::from)),
        );
        let Some(me) = self.me() else { return };
        if let Some((deadline, brief)) = resuming
            && !info.stopped_by_us
            && self.rt.clock.now_ms() < deadline
            && let Ok(run) = self.get(run_id)
        {
            let me = Arc::clone(&me);
            tokio::spawn(async move { me.resume_failed(run, brief).await });
        }
        if let Some(start) = retry
            && let Ok(run) = self.get(run_id)
        {
            tokio::spawn(async move { me.restart_after_trust(run, start, queued).await });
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
        if matches!(run.state, RunState::Queued | RunState::Starting) && !headless_starting {
            // No session yet, so no inbox; delivered once SessionStart arrives.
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
        for action in &actions {
            if self.sup.deliver(&run.id, action, &at_prompt).await == DeliverResult::Delivered {
                tracing::info!(run_id = run.id, msg_id, "delivered");
                return SendOutcome::Delivered;
            }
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

    pub(super) fn spawn_flush(&self, run_id: &str) {
        if let Some(me) = self.me() {
            let id = run_id.to_owned();
            tokio::spawn(async move { me.flush_queued(&id).await });
        }
    }

    async fn flush_queued(&self, run_id: &str) {
        let q = {
            let mut st = lock(&self.st);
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
            st.queued.remove(run_id).unwrap_or_default()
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
            return self.get(&run.id);
        }
        if run.state.is_terminal() {
            return Ok(run);
        }
        if opts.finished {
            lock(&self.st).finishing.insert(run.id.clone());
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
        self.get(&run.id)
    }
}
