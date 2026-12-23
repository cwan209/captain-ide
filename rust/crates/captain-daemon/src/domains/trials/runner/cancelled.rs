//! A task cancelled while a trial of it runs: the trial stops, as the task's own agents do. It went
//! on to its end instead, and a restart started the cancelled task's workers again, up to the whole
//! budget (exploratory C25, 12/23). One started on a task that was cancelled already runs.

use std::sync::Arc;

use captain_core::TrialState;
use captain_core::domains::trials::{StopTrialParams, TrialFull, TrialListParams};
use captain_protocol::CaptainError;
use serde_json::Value;

use crate::domains::tasks::decided::cancelled_after;
use crate::domains::trials::Trials;
use crate::events::Committed;

/// Bus listener, under the store lock: only reads the batch.
pub(crate) fn cancels_a_task(batch: &Committed) -> bool {
    batch.0.iter().any(|e| {
        let intent = || e.json.get("payload")?.get("after")?.get("intent")?.as_str();
        e.json.get("type").and_then(Value::as_str) == Some("task.updated")
            && intent() == Some("cancelled")
    })
}

impl Trials {
    pub(super) fn task_cancelled(&self, full: &TrialFull) -> Result<bool, CaptainError> {
        self.store
            .query(|c| cancelled_after(c, &full.trial.task_id, &full.trial.created_at))
    }

    pub(crate) async fn stop_cancelled(self: Arc<Self>) {
        let running = self.store.query(|c| {
            c.trial_list(&TrialListParams {
                task_id: None,
                state: Some(TrialState::Running),
            })
        });
        for full in running.unwrap_or_default() {
            let id = &full.trial.id;
            match self.task_cancelled(&full) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    tracing::warn!(trial = id, error = %e, "is its task cancelled?");
                    continue;
                }
            }
            let p = StopTrialParams {
                trial_id: id.clone(),
                usage: self.close_all(&full).await,
            };
            match self
                .store
                .command_as("system", |c, ctx| c.trial_stop(ctx, &p))
            {
                Ok(_) => tracing::info!(trial = id, "trial stopped: its task was cancelled"),
                Err(e) => tracing::warn!(trial = id, error = %e, "trial not stopped"),
            }
        }
    }
}
