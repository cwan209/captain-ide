//! The check of a light task: a command or two on low effort, such as approving a PR (Luke 12/24). Its
//! check must not cost more than the work: the verifier runs on low effort too, and the person's own
//! checks (a whole build and test run) are left out where the task changed no file.

use std::path::Path;

use captain_core::{RunRole, Task};
use captain_protocol::CaptainError;

use super::Verify;
use crate::domains::git::worktrees::{OwnWork, TaskPlace};
use crate::domains::tasks::inherit;
use crate::domains::workspace_config::checks_of;

const LOW: &str = "low";

/// In place of the line about the repository's own checks.
pub(super) const NO_FILE_CHANGED: &str = "- This task changed no file, so do not run the repository's linters, build or tests unless a criterion names them. Look at what the criteria name, with the one command that shows it where there is one, and record the verdict.";

impl Verify {
    /// Low for a light task without subtasks where a mistake costs little; else the model's own default.
    pub(super) fn verifier_effort(&self, task_id: &str) -> Result<Option<String>, CaptainError> {
        let node = self.store.query(|c| c.task_get(task_id))?.task;
        if node.child_count > 0 || self.is_careful(&node.task)? {
            return Ok(None);
        }
        let effort = inherit::effort(&self.rt.config, &self.store, &node.task, RunRole::Worker)?;
        Ok(effort.filter(|e| e == LOW))
    }

    /// The person's own checks for work in `repo`.
    pub(super) fn checks_for(&self, repo: Option<&str>) -> Result<Vec<String>, CaptainError> {
        repo.map_or_else(
            || Ok(Vec::new()),
            |r| checks_of(&self.rt.config, Path::new(r)),
        )
    }

    /// Whether `task` is light and changed no file.
    pub(super) async fn light_and_untouched(
        &self,
        task: &Task,
        own: Option<&OwnWork>,
        place: &TaskPlace,
    ) -> Result<bool, CaptainError> {
        let Some(own) = own.filter(|o| o.landed.is_empty()) else {
            return Ok(false);
        };
        if self.verifier_effort(&task.id)?.is_none() {
            return Ok(false);
        }
        let at = Path::new(place.path());
        Ok(self.worktrees.same_as(at, &own.base).await)
    }
}

#[cfg(test)]
#[path = "light_tests.rs"]
mod tests;
