//! One worker per task at a time: two edited one worktree (Mac mini 12/16).

use captain_protocol::{CaptainError, IdKind};
use serde_json::json;

use crate::error::{ErrorExt, conflict};
use crate::model::RunState;
use crate::sql::{resolve_id, scalar};
use crate::{Core, Result};

/// The run that has the task, when a start was refused because of it.
#[must_use]
pub fn worker_in_the_way(e: &CaptainError) -> Option<&str> {
    (e.body.code == captain_protocol::ErrorCode::Conflict)
        .then_some(e.body.data.as_ref()?.get("runId")?.as_str())
        .flatten()
}

impl Core {
    /// Refuses when a worker run of the task has not ended. `trials`: a trial variant's worker
    /// counts too, although it has a worktree of its own. Not part of `run_create`, which behaves
    /// as the TS core's: the daemon calls both under one lock.
    pub fn check_no_worker(&self, task_id: &str, trials: bool) -> Result<()> {
        let task_id = resolve_id(&self.conn, IdKind::Task, task_id)?;
        let unfinished: Vec<&str> = RunState::ALL
            .iter()
            .filter(|s| **s == RunState::Queued || s.is_live())
            .map(|s| s.as_str())
            .collect();
        let busy = scalar(
            &self.conn,
            "SELECT id FROM runs WHERE task_id = ?1 AND role = 'worker' AND (?2 OR trial_id IS NULL)
               AND state IN (SELECT value FROM json_each(?3)) ORDER BY id DESC LIMIT 1",
            &[&task_id, &trials, &json!(unfinished).to_string()],
        )?;
        let Some(busy) = busy.as_str() else {
            return Ok(());
        };
        Err(
            conflict(format!("{task_id} already has a worker running ({busy})"))
                .hint(format!(
                    "talk to it with capi run send {busy}, or stop it first"
                ))
                .data(json!({ "runId": busy })),
        )
    }
}
