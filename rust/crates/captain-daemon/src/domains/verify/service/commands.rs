//! The verify commands of a check, run on work that does not move under them.

use std::path::Path;
use std::time::Duration;

use captain_core::domains::verdicts::RecordVerdictParams;
use captain_core::{Run, Task, Verdict, VerdictResult, VerdictStage};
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

    /// Records how the person's commands ended. The verdict, if one failed: the check is over.
    pub(super) async fn commands_ended(
        &self,
        task: &Task,
        commands: &[String],
        results: &[CommandResult],
        worker: Option<&Run>,
        live: &Live<'_>,
    ) -> Result<Option<Verdict>, CaptainError> {
        let failed = results.iter().find(|r| !r.ok);
        // Before the verdict: whoever hears of it reads them at once.
        if let (Some(_), Some(w)) = (failed, worker) {
            live.keep(&self.rt.config.runs_dir, std::slice::from_ref(&w.id));
        }
        let verdict = self.record(&RecordVerdictParams {
            task_id: task.id.clone(),
            run_id: worker.map(|w| w.id.clone()),
            verifier_run_id: None,
            stage: VerdictStage::Commands,
            result: if failed.is_none() {
                VerdictResult::Pass
            } else {
                VerdictResult::Fail
            },
            passed: None,
            total: None,
            summary: failed.map_or_else(
                || format!("verify commands passed: {}", commands.join(", ")),
                |f| format!("`{}` failed:\n{}", f.command, f.output),
            ),
        })?;
        if failed.is_none() {
            return Ok(None);
        }
        self.lock().in_flight.remove(&task.id);
        self.failed(task, &verdict, worker).await?;
        Ok(Some(verdict))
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
