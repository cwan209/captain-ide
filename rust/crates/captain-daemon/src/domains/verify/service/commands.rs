//! The verify commands of a check, run on work that does not move under them.

use std::path::Path;
use std::time::Duration;

use captain_protocol::CaptainError;

use super::super::shell::{CommandResult, Jail};
use super::checks::Live;
use super::{Flight, Verify};

/// How often they run when commits keep coming under them.
const ROUNDS: usize = 3;
/// How often it is looked at whether the check they belong to is still wanted.
const LOOK: Duration = Duration::from_millis(500);

impl Verify {
    /// Up to the first that fails. A commit made while they ran (its worker is not done, or the
    /// person asked for more) was not what they looked at: once more, on the work as it is now.
    /// `None`: commits kept coming. Once the check that began at event `since` was dropped, they
    /// are stopped: a suite nobody waits for took minutes of the machine from the next check.
    pub(super) async fn run_commands(
        &self,
        task_id: &str,
        cwd: &Path,
        live: &Live<'_>,
        since: i64,
    ) -> Result<Option<Vec<CommandResult>>, CaptainError> {
        if live.is_empty() {
            return Ok(Some(Vec::new()));
        }
        self.checks.end_left(task_id).await;
        let jail: Jail = self.jail(cwd).await;
        for _ in 0..ROUNDS {
            let before = self.worktrees.head(task_id).await?;
            let results = tokio::select! {
                r = live.run(cwd, self.timeout, &jail) => r,
                () = self.dropped(task_id, since) => {
                    tracing::info!(task = task_id, "the check was dropped: its commands are stopped");
                    return Ok(Some(Vec::new()));
                }
            };
            if before == self.worktrees.head(task_id).await? || !self.in_commands(task_id, since) {
                return Ok(Some(results));
            }
            tracing::info!(task = task_id, "a commit came during the verify commands");
        }
        Ok(None)
    }

    /// Whether the check that began at event `since` is still the task's, and at its commands.
    pub(super) fn in_commands(&self, task_id: &str, since: i64) -> bool {
        matches!(self.lock().in_flight.get(task_id), Some(Flight::Commands(s)) if *s == since)
    }

    async fn dropped(&self, task_id: &str, since: i64) {
        while self.in_commands(task_id, since) {
            tokio::time::sleep(LOOK).await;
        }
    }
}

#[cfg(test)]
#[path = "commands_tests.rs"]
mod commands_tests;
