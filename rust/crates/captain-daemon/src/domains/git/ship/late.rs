//! Commits that came after the work was looked at do not land with it (exploratory test, 12/23).
//! Work a check passed is checked again; the person is asked again about work they said to merge.

use std::path::Path;

use captain_core::domains::tasks::{LogParams, TaskPatch, UpdateParams};
use captain_core::{Task, TaskIntent};
use captain_protocol::CaptainError;

use super::ShipTrees;
use super::unverified::MERGE;

/// Commits named in the note or on the card.
const SHOWN: usize = 5;
/// After the offer to deliver, before the commits. The desktop card reads it.
const SINCE_ASKED: &str = " Added since you were asked: ";

/// The task was put up for a check that has to be started: only an agent's own handover starts one.
/// Should the daemon stop first, the next one finds the task and starts it.
#[derive(Debug, Clone)]
pub struct CheckAgain(pub String);

impl ShipTrees {
    /// Whether `tip` holds commits nobody looked at; then they are on their way to be.
    pub(super) async fn late(
        &self,
        task: &Task,
        repo: &Path,
        tip: &str,
        base: &str,
    ) -> Result<bool, CaptainError> {
        let mut late = self.worktrees.came_after(repo, &task.id, tip, base).await?;
        if late.is_empty() {
            return Ok(false);
        }
        let more = late.len().saturating_sub(SHOWN);
        late.truncate(SHOWN);
        if more > 0 {
            late.push(format!("{more} more"));
        }
        let names = late.join(", ");
        if !self.passed(&task.id)? {
            self.offer_card(task, repo, base, MERGE, &format!("{SINCE_ASKED}{names}"))
                .await?;
            return Ok(true);
        }
        tracing::info!(task = task.id, names, "not landed: commits after the check");
        let now = self.current(task)?;
        if now.intent != TaskIntent::Done {
            return Ok(true);
        }
        let log = LogParams {
            id: task.id.clone(),
            kind: "note".into(),
            text: format!(
                "Not merged into {base} yet: its branch got commits after the check that passed, so it is checked again: {names}"
            ),
        };
        let again = UpdateParams {
            id: task.id.clone(),
            expect_version: now.version,
            patch: TaskPatch {
                intent: Some(TaskIntent::Verify),
                ..TaskPatch::default()
            },
        };
        self.store.command_as("system", |c, ctx| {
            c.task_log(ctx, &log)?;
            c.task_update(ctx, &again)
        })?;
        self.rt.bus.emit(&CheckAgain(task.id.clone()));
        Ok(true)
    }
}

#[cfg(test)]
#[path = "late_tests.rs"]
mod tests;
