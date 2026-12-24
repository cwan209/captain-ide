//! A handover whose commits are not on the task's branch (exploratory G3, 12/22). A verifier
//! passes such work, since the files are in the worktree, and then nothing lands.

use captain_core::{RecordVerdictParams, Run, Task, Verdict, VerdictResult, VerdictStage};
use captain_protocol::CaptainError;

use super::Verify;
use crate::domains::git::worktrees::OnBranch;

impl Verify {
    /// Puts the commits on the task's branch. When that takes a decision the check fails, which
    /// sends the task back to its worker and shows a card.
    pub(super) async fn off_branch(
        &self,
        task: &Task,
        worker: Option<&Run>,
    ) -> Result<Option<Verdict>, CaptainError> {
        let (OnBranch::Stray(why) | OnBranch::Elsewhere(why)) =
            self.worktrees.settle_branch(&task.id).await?
        else {
            return Ok(None);
        };
        let verdict = self.record(&RecordVerdictParams {
            task_id: task.id.clone(),
            run_id: worker.map(|w| w.id.clone()),
            verifier_run_id: None,
            stage: VerdictStage::Commands,
            result: VerdictResult::Fail,
            passed: None,
            total: None,
            summary: format!(
                "Nothing was checked: {why}. Only {} is delivered. Finish or abort what is under way, put this task's own work on that branch (nobody else's commits; nothing, if it changed nothing), and leave it checked out.",
                self.worktrees.branch_of(&task.id)
            ),
        })?;
        self.lock().in_flight.remove(&task.id);
        self.failed(task, &verdict, worker).await?;
        Ok(Some(verdict))
    }
}
