//! Finishing verifications a daemon restart cut short (#245).

use super::super::in_flight::Saved;
use super::{Panel, Verify};
use crate::run_control::short_id;
use captain_core::{TaskIntent, Verdict};
use captain_protocol::CaptainError;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Instant;

impl Verify {
    /// Verifications the last daemon left unfinished (#245). Its verifiers are gone: the runs
    /// reconciler marks them interrupted and does not resume them. A panel that had all answered
    /// is judged on those verdicts; anything less starts over.
    pub(super) async fn recover(self: Arc<Self>, pending: HashMap<String, Saved>) {
        for (task_id, saved) in pending {
            if let Err(err) = self.recover_one(&task_id, saved).await {
                tracing::warn!(task = task_id, error = %err, "could not finish a verification cut short by a restart");
                let id = short_id(&task_id);
                let _ = self.stuck(
                    &task_id,
                    format!(
                        "Verification of {id} was cut short by a daemon restart and could not be finished or started again ({}). Verify it again: `capi task verify {id}`.",
                        err.body.message
                    ),
                );
            }
        }
    }

    pub(super) async fn recover_one(
        self: &Arc<Self>,
        task_id: &str,
        saved: Saved,
    ) -> Result<(), CaptainError> {
        let Ok(got) = self.store.query(|c| c.task_get(task_id)) else {
            self.saved.forget(task_id);
            return Ok(());
        };
        let task = got.task.task;
        if task.archived_at.is_some()
            || matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled)
            || self.lock().in_flight.contains_key(task_id)
        {
            self.saved.forget(task_id);
            return Ok(());
        }
        let since = saved.since.unwrap_or_else(|| self.log_head());
        if self.withdrawn(task_id, since)? {
            self.saved.forget(task_id);
            return self.note_dropped(task_id);
        }
        let verdicts: HashMap<String, Verdict> = self
            .store
            .query(|c| c.verdict_list(task_id))?
            .into_iter()
            .filter_map(|v| {
                let r = v.verifier_run_id.clone()?;
                saved.runs.contains(&r).then_some((r, v))
            })
            .collect();
        let answered =
            !saved.runs.is_empty() && saved.runs.iter().all(|r| verdicts.contains_key(r));
        if answered {
            let place = self.worktrees.place(task_id).await?;
            let unchanged = match &saved.before {
                Some(b) => self.worktrees.state_of(&place).await == *b,
                None => true,
            };
            if unchanged {
                tracing::info!(
                    task = task_id,
                    "judging a verification a daemon restart cut short"
                );
                let panel = Panel {
                    id: 0,
                    runs: saved.runs,
                    verdicts,
                    silent: HashSet::new(),
                    models: saved.models,
                    brief: String::new(),
                    before: saved.before.unwrap_or_default(),
                    retried: true,
                    started: Instant::now(),
                    seq: i64::MAX,
                    since,
                    starting: false,
                    busy: HashSet::new(),
                };
                let out = self.judged(task_id, &panel).await;
                self.saved.forget(task_id);
                return out;
            }
        }
        tracing::info!(
            task = task_id,
            "verifying again after a daemon restart cut it short"
        );
        self.saved.forget(task_id);
        let models = (!saved.models.is_empty()).then_some(saved.models);
        self.verify_since(task_id, None, models.as_deref(), since)
            .await
            .map(|_| ())
    }
}
