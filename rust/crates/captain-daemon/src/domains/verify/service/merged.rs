//! Checks of a finished task into whose branch Captain merged other work (`git/ship/recheck.rs`).

use std::sync::Arc;

use captain_core::{Task, TaskIntent, Verdict, VerdictResult};
use captain_protocol::CaptainError;

use super::findings::nothing_failed;
use super::{Flight, Verify};
use crate::domains::git::ship::recheck::{Broke, was_recheck};

impl Verify {
    /// More was merged in: a check under way is of what is gone, and would take the merge for
    /// something the verifier did.
    pub(super) fn drop_merged(self: &Arc<Self>, task_id: &str) {
        let done = self
            .store
            .query(|c| c.task_get(task_id))
            .is_ok_and(|t| t.task.task.intent == TaskIntent::Done);
        if !done {
            return;
        }
        let Some(flight) = self.lock().in_flight.remove(task_id) else {
            return;
        };
        self.saved.forget(task_id);
        if let Flight::Panel(p) = flight {
            let me = Arc::clone(self);
            tokio::spawn(async move {
                for run in &p.runs {
                    me.stop_quietly(run).await;
                }
            });
        }
    }

    /// Whether a failed check is the one after such a merge: its agent gets it from there, and no
    /// card is filed here. A criterion that could not be checked this time was met before.
    pub(super) fn broke(&self, task: &Task, v: &Verdict) -> Result<bool, CaptainError> {
        let ours = self.store.query(|c| {
            Ok(c.task_get(&task.id)?.task.task.intent == TaskIntent::Done
                && was_recheck(c, &task.id)?)
        })?;
        if ours && v.result != VerdictResult::Pass && !nothing_failed(v) {
            self.rt.bus.emit(&Broke {
                task: task.id.clone(),
                why: v.summary.clone(),
            });
        }
        Ok(ours)
    }
}
