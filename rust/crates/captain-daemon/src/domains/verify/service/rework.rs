//! A task whose worker is still changing it is not ready to judge (dogfood #343): the person told
//! the worker something while its task was being verified, the worker committed, and the verdict
//! was voided with a card telling the person to undo what "the verifier" did. Such a check is
//! dropped and the task goes back to its worker, who hands it over again when it is done.

use std::sync::Arc;

use captain_adapters::Origin;
use captain_core::{RunState, TaskIntent};
use captain_protocol::CaptainError;

use super::{Flight, Verify};
use crate::run_control::short_id;

impl Verify {
    /// The person spoke to `task_id`'s worker (typed in its terminal, or sent it a message).
    /// Returns whether a check was dropped for it.
    pub async fn person_spoke_to_worker(
        self: &Arc<Self>,
        task_id: &str,
    ) -> Result<bool, CaptainError> {
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        let flight = self.lock().in_flight.remove(task_id);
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

    /// The worktree changed during the check while its worker was still at work: that is the
    /// worker's change, not the verifier's, so nothing is undone and nobody is asked.
    pub(super) async fn worker_still_working(&self, task_id: &str) -> Result<bool, CaptainError> {
        let busy = self
            .worker_of(task_id)?
            .is_some_and(|w| matches!(w.state, RunState::Working | RunState::WaitingPermission));
        if busy {
            self.back_to_worker(
                task_id,
                "Your worktree changed while this task was being verified, so the check was dropped.",
            )
            .await?;
        }
        Ok(busy)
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
