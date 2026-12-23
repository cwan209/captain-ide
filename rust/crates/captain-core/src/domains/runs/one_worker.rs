//! One worker and one leader per task at a time: two workers edited one worktree (Mac mini 12/16),
//! two leaders planned one tree (exploratory test 12/23). Verifiers may be many.

use captain_protocol::{CaptainError, IdKind};
use serde_json::json;

use crate::error::{ErrorExt, conflict};
use crate::model::{RunRole, RunState};
use crate::sql::{resolve_id, scalar};
use crate::{Core, Result};

/// The run that has the task, when a start was refused because of it.
#[must_use]
pub fn run_in_the_way(e: &CaptainError) -> Option<&str> {
    (e.body.code == captain_protocol::ErrorCode::Conflict)
        .then_some(e.body.data.as_ref()?.get("runId")?.as_str())
        .flatten()
}

impl Core {
    /// Refuses when a run of the task in this `role` has not ended. `trials`: a trial variant's worker
    /// counts too, although it has a worktree of its own. Not part of `run_create`, which behaves
    /// as the TS core's: the daemon calls both under one lock.
    pub fn check_role_free(&self, task_id: &str, role: RunRole, trials: bool) -> Result<()> {
        if !matches!(role, RunRole::Worker | RunRole::Leader) {
            return Ok(());
        }
        let task_id = resolve_id(&self.conn, IdKind::Task, task_id)?;
        let unfinished: Vec<&str> = RunState::ALL
            .iter()
            .filter(|s| **s == RunState::Queued || s.is_live())
            .map(|s| s.as_str())
            .collect();
        let busy = scalar(
            &self.conn,
            "SELECT id FROM runs WHERE task_id = ?1 AND role = ?4 AND (?2 OR trial_id IS NULL)
               AND state IN (SELECT value FROM json_each(?3)) ORDER BY id DESC LIMIT 1",
            &[
                &task_id,
                &trials,
                &json!(unfinished).to_string(),
                &role.as_str(),
            ],
        )?;
        let Some(busy) = busy.as_str() else {
            return Ok(());
        };
        Err(conflict(format!(
            "{task_id} already has a {} running ({busy})",
            role.as_str()
        ))
        .hint(format!(
            "talk to it with capi run send {busy}, or stop it first"
        ))
        .data(json!({ "runId": busy })))
    }
}
