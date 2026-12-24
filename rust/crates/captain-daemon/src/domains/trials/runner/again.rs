//! A verifier that ran its turn and said nothing. An ordinary check starts a second one at once; an
//! eval kept the variant without a verdict, its worker paid for (exploratory HS114, 12/24).

use std::path::Path;
use std::sync::Arc;

use captain_core::domains::trials::{TrialFull, TrialVariantRow};
use captain_core::{RunRole, TrialCommands};
use captain_protocol::CaptainError;

use super::super::Trials;
use crate::domains::workspace_config;

impl Trials {
    /// Starts a second verifier for the variant, once. Whether it did.
    pub(super) async fn verify_again(
        self: &Arc<Self>,
        full: &TrialFull,
        row: &TrialVariantRow,
        commands_result: TrialCommands,
    ) -> Result<bool, CaptainError> {
        if self.rt.shutdown.is_cancelled() || self.is_closing(&full.trial.id) {
            return Ok(false);
        }
        // Counted from the runs, so that a restart of the daemon does not allow a third.
        if self.runs_of(full, row.variant, RunRole::Verifier).len() > 1 {
            return Ok(false);
        }
        let Some(worker_run) = &row.run_id else {
            return Ok(false);
        };
        let repo = self.worktrees.repo_for(Some(&full.trial.task_id)).await?;
        let commands = workspace_config::checks_of(&self.rt.config, Path::new(&repo))?;
        tracing::info!(
            trial = full.trial.id,
            variant = row.variant,
            "a verifier ended without a verdict; starting it again"
        );
        self.start_verifier(full, row, worker_run, commands_result, &commands)
            .await?;
        Ok(true)
    }
}
