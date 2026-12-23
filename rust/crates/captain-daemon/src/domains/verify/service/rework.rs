//! A task whose worker is still changing it is not ready to judge (dogfood #343): the person told
//! the worker something while its task was being verified, the worker committed, and the verdict
//! was voided with a card telling the person to undo what "the verifier" did. Such a check is
//! dropped and the task goes back to its worker, who hands it over again when it is done.

use std::sync::Arc;
use std::time::{Duration, Instant};

use captain_adapters::Origin;
use captain_core::{ReadEventsParams, RunState, TaskIntent};
use captain_protocol::CaptainError;

use super::{Flight, Panel, Verify};
use crate::run_control::short_id;

impl Verify {
    /// The person spoke to `task_id`'s worker (typed in its terminal, or sent it a message).
    /// Returns whether a check was dropped for it.
    pub async fn person_spoke_to_worker(
        self: &Arc<Self>,
        task_id: &str,
    ) -> Result<bool, CaptainError> {
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        let flight = {
            let mut st = self.lock();
            st.spoke.insert(task_id.to_owned(), Instant::now());
            st.in_flight.remove(task_id)
        };
        if flight.is_none() && task.intent != TaskIntent::Verify {
            return Ok(false);
        }
        if let Some(Flight::Panel(p)) = &flight {
            self.saved.done(task_id, p.id);
            for run in &p.runs {
                self.stop_quietly(run).await;
            }
        }
        if flight.is_none() {
            self.saved.forget(task_id);
        }
        self.back_to_worker(
            task_id,
            "The person spoke to you while this task was being verified, so that check was dropped.",
        )
        .await?;
        Ok(true)
    }

    /// The worktree changed during the check while its worker was still at work, or after the
    /// person spoke to the worker around the time it handed over: that is the worker's change,
    /// not the verifier's, so nothing is undone and nobody is asked. Dogfood r4 (#392): the person
    /// typed a line just as the worker ran `capi task set --intent verify`; the line was noted
    /// while the task was still todo, the worker acted on it during the check, and the verdict
    /// was voided with a card to the person.
    ///
    /// Also when the worker had a turn during the check (#670): someone gave it more work (a new
    /// brief, a message from its leader), it committed while the verifier ran, then went idle again
    /// before the verdict came.
    pub(super) async fn worker_still_working(
        &self,
        task_id: &str,
        flight: &Panel,
    ) -> Result<bool, CaptainError> {
        let spoke = self.lock().spoke.get(task_id).copied();
        let worker = self.worker_of(task_id)?;
        let busy = worker.as_ref().is_some_and(|w| {
            matches!(w.state, RunState::Working | RunState::WaitingPermission)
                || self.turned_since(&w.id, flight.seq)
        }) || spoke.is_some_and(|t| spoke_near(t, flight.started));
        if busy {
            self.back_to_worker(
                task_id,
                "Your worktree changed while this task was being verified, so the check was dropped.",
            )
            .await?;
        }
        Ok(busy)
    }

    /// The event log's head, kept when a check starts.
    pub(super) fn log_head(&self) -> i64 {
        self.store
            .query(captain_core::Core::last_seq)
            .unwrap_or(i64::MAX)
    }

    /// Whether `run` started a turn after event `seq` (the end of the turn that handed the task
    /// over is no new turn).
    pub(super) fn turned_since(&self, run: &str, seq: i64) -> bool {
        let p = ReadEventsParams {
            since: seq,
            limit: Some(1000),
            entity: Some("run".into()),
            entity_id: Some(run.to_owned()),
            ..ReadEventsParams::default()
        };
        self.store.query(|c| c.read_events(&p)).is_ok_and(|evs| {
            evs.iter().any(|e| {
                e.payload
                    .get("after")
                    .and_then(|a| a.get("state"))
                    .and_then(|s| s.as_str())
                    == Some("working")
            })
        })
    }

    async fn back_to_worker(&self, task_id: &str, why: &str) -> Result<(), CaptainError> {
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        if task.intent == TaskIntent::Verify {
            self.set_intent(&task, TaskIntent::Todo)?;
        }
        tracing::info!(
            task = task_id,
            "check dropped: the worker is still changing the task"
        );
        if let Some(w) = self.worker_of(task_id)?.filter(|w| w.state.is_live()) {
            let id = short_id(task_id);
            let text = format!(
                "[captain] {why} When you are done, hand it over again: `capi task set {id} --intent verify --expect-version <version from capi task get>`."
            );
            if let Err(err) = self
                .rt
                .run_control()
                .send_to_run(&w.id, &text, Origin::System)
                .await
            {
                tracing::warn!(run = w.id, error = %err, "could not tell the worker");
            }
        }
        Ok(())
    }
}

/// Words the person said to the worker this close before the check began may still be in the
/// worker's turn when it hands over.
const HANDOVER_GRACE: Duration = Duration::from_secs(120);

fn spoke_near(spoke: Instant, started: Instant) -> bool {
    spoke + HANDOVER_GRACE >= started
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{Harness, live_run};
    use captain_core::RunRole;

    /// #670: the worker took a new brief, committed during the check and went idle before the
    /// verdict; only its new turn tells its change from the verifier's.
    #[tokio::test]
    async fn a_new_worker_turn_during_the_check_is_seen_but_the_handover_turn_end_is_not() {
        let h = Harness::new(true).await;
        let task = h
            .ok(
                "task.create",
                serde_json::json!({"title": "t", "brief": "b"}),
            )
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let run = live_run(&h.store, Some(&task), RunRole::Worker).id;
        let to = |state: &str| {
            let p: captain_core::domains::runs::TransitionParams = serde_json::from_value(
                serde_json::json!({"id": run, "to": state, "confidence": "certain", "signal": "hook"}),
            )
            .unwrap();
            h.store
                .command_as("system", |c, ctx| c.run_transition(ctx, &p))
                .unwrap();
        };
        to("working");
        let v = &h.domains.verify;
        let seq = h.store.query(captain_core::Core::last_seq).unwrap();
        to("idle");
        assert!(
            !v.turned_since(&run, seq),
            "the handover turn ending is no new turn"
        );
        to("working");
        to("idle");
        assert!(v.turned_since(&run, seq));
    }

    #[test]
    fn words_just_before_or_during_the_check_count() {
        let started = Instant::now();
        assert!(spoke_near(started, started));
        assert!(spoke_near(started + Duration::from_secs(5), started));
        if let Some(t) = started.checked_sub(Duration::from_secs(1)) {
            assert!(spoke_near(t, started));
        }
        if let Some(t) = started.checked_sub(Duration::from_secs(600)) {
            assert!(!spoke_near(t, started));
        }
    }
}
