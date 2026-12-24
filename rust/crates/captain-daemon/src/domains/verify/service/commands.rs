//! The verify commands of a check, run on work that does not move under them.

use std::path::Path;

use captain_protocol::CaptainError;

use super::super::shell::{CommandResult, Jail};
use super::Verify;
use super::checks::Live;

/// How often they run when commits keep coming under them.
const ROUNDS: usize = 3;

impl Verify {
    /// Up to the first that fails. A commit made while they ran (its worker is not done, or the
    /// person asked for more) was not what they looked at: once more, on the work as it is now.
    /// `None`: commits kept coming.
    pub(super) async fn run_commands(
        &self,
        task_id: &str,
        cwd: &Path,
        live: &Live<'_>,
    ) -> Result<Option<Vec<CommandResult>>, CaptainError> {
        if live.is_empty() {
            return Ok(Some(Vec::new()));
        }
        let jail: Jail = self.jail(cwd).await;
        for _ in 0..ROUNDS {
            let before = self.worktrees.head(task_id).await?;
            let results = live.run(cwd, self.timeout, &jail).await;
            if before == self.worktrees.head(task_id).await? || !self.is_checking(task_id) {
                return Ok(Some(results));
            }
            tracing::info!(task = task_id, "a commit came during the verify commands");
        }
        Ok(None)
    }
}
