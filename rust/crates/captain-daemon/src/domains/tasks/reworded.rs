//! A worker reads its task once, at the start. When the task's done-when lines or brief change
//! while it works, it is told: it went on by the old text and learned of the new one only from a
//! failed check (exploratory test 12/23).

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use captain_adapters::Origin;
use captain_core::domains::runs::RunListParams;
use captain_core::{Run, RunRole, RunState, TaskIntent};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::Tasks;
use crate::events::Committed;
use crate::run_control::short_id;

/// Lines of a table are changed one after another: one message for all of them.
const DEFAULT_WAIT_MS: u64 = 8000;

/// One change of a task's text.
#[derive(Debug, Clone, Default)]
pub(super) struct Change {
    task: String,
    /// Who made it, and when.
    actor: String,
    at: String,
    done_when: bool,
    brief: bool,
}

/// Changes not told yet, by task, with how many came in.
#[derive(Debug, Default)]
pub(super) struct Untold(Mutex<HashMap<String, (Change, u64)>>);

impl Untold {
    fn lock(&self) -> MutexGuard<'_, HashMap<String, (Change, u64)>> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn add(&self, c: Change) -> u64 {
        let mut all = self.lock();
        let (sum, n) = all.entry(c.task.clone()).or_default();
        let (done_when, brief) = (sum.done_when || c.done_when, sum.brief || c.brief);
        *sum = Change {
            done_when,
            brief,
            ..c
        };
        *n += 1;
        *n
    }

    /// The sum of the changes, unless another came in after the `n`th.
    fn take(&self, task: &str, n: u64) -> Option<Change> {
        let mut all = self.lock();
        if all.get(task)?.1 != n {
            return None;
        }
        all.remove(task).map(|(c, _)| c)
    }
}

fn changes(batch: &Committed) -> Vec<Change> {
    let text = |j: &Value, k: &str| {
        j.get(k)
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    batch
        .0
        .iter()
        .filter(|e| e.entity == "task" && text(&e.json, "type") == "task.updated")
        .filter_map(|e| {
            let after = e.json.get("payload")?.get("after")?;
            let c = Change {
                task: e.entity_id.clone(),
                actor: text(&e.json, "actor"),
                at: text(&e.json, "ts"),
                done_when: after.get("acceptance").is_some(),
                brief: after.get("brief").is_some(),
            };
            (c.done_when || c.brief).then_some(c)
        })
        .collect()
}

impl Tasks {
    /// Bus listener, under the store lock: only reads the batch.
    pub(super) fn on_reworded(self: &Arc<Self>, batch: &Committed) {
        let wait = self
            .rt
            .config
            .test_ms("CAPTAIN_TEST_COMMENT_BATCH_MS")
            .unwrap_or(DEFAULT_WAIT_MS);
        for c in changes(batch) {
            let task = c.task.clone();
            let n = self.untold.add(c);
            let me = Arc::clone(self);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(wait)).await;
                let Some(c) = me.untold.take(&task, n) else {
                    return;
                };
                if let Err(e) = me.tell_worker(&c).await {
                    tracing::warn!(task, error = %e, "could not tell a worker its task changed");
                }
            });
        }
    }

    async fn tell_worker(&self, c: &Change) -> Result<(), CaptainError> {
        let Some(run) = self.worker_on_old_text(c)? else {
            return Ok(());
        };
        let id = short_id(&c.task);
        let what = match (c.done_when, c.brief) {
            (true, true) => "brief and done-when lines",
            (true, false) => "done-when lines",
            _ => "brief",
        };
        let text = format!(
            "[captain] The {what} of your task {id} changed while you were working. Read it again (`capi task brief {id}`) and go by the new text: that is what your work is checked against. Keep what still fits."
        );
        self.rt
            .run_control()
            .send_to_run(&run.id, &text, Origin::System)
            .await
            .map(|_| ())
    }

    /// The task's live worker, when it started before the change and did not make it itself. Once
    /// the task is handed over the check reads the new text (verify/service/reworded.rs).
    fn worker_on_old_text(&self, c: &Change) -> Result<Option<Run>, CaptainError> {
        self.store.query(|core| {
            if core.task_get(&c.task)?.task.task.intent != TaskIntent::Todo {
                return Ok(None);
            }
            let runs = core.run_list(&RunListParams {
                task_id: Some(c.task.clone()),
                limit: Some(50),
                ..RunListParams::default()
            })?;
            Ok(runs.items.into_iter().find(|r| {
                r.role == RunRole::Worker
                    && r.trial_id.is_none()
                    && (r.state.is_live() || r.state == RunState::Queued)
                    && r.created_at < c.at
                    && c.actor != format!("run:{}", r.id)
            }))
        })
    }
}

#[cfg(test)]
#[path = "reworded_tests.rs"]
mod tests;
