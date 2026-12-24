//! Two stacked PRs merged one right after the other. The upper one goes against the lower one's
//! branch until the daemon hears of the first merge and points it at the default branch. Merged
//! before that, GitHub puts it into a branch that is merged already, says "merged", and the work
//! reaches nobody.

use std::path::Path;
use std::sync::PoisonError;

use captain_core::{Task, TaskIntent};
use captain_protocol::CaptainError;

use super::again::Pr;
use super::{ShipTrees, auto_pr};
use crate::domains::git::cmd::git;
use crate::domains::git::worktrees::is_task_branch;
use crate::domains::workspace_config::PullRequestMode;

impl ShipTrees {
    /// `pr` was merged into the branch of another task's PR after that one was merged. `false` also
    /// when git cannot tell.
    pub(super) async fn missed_main(&self, repo: &Path, pr: &Pr) -> Result<bool, CaptainError> {
        let base = &pr.base_ref_name;
        if pr.state != "MERGED" || !is_task_branch(base) {
            return Ok(false);
        }
        let (Some(made), Some(below)) = (&pr.merge_commit, self.merged_pr(repo, base).await?)
        else {
            return Ok(false);
        };
        // The merge is on origin only.
        if self.worktrees.fetch_branch(repo, base).await.is_err() {
            return Ok(false);
        }
        self.fetch_head(repo, &below).await;
        let opts = self.worktrees.git_options(repo);
        let inside = [
            "merge-base",
            "--is-ancestor",
            &made.oid,
            &below.head_ref_oid,
        ];
        // 1 = it is not; anything else is git not knowing one of the two.
        Ok(Box::pin(git(repo, &inside, &opts)).await.code == 1)
    }

    /// `pr` was merged into a branch whose own PR the person had closed. GitHub says "merged", and the
    /// work goes nowhere (random test, 12/24). Another PR would bring what they closed along, so they
    /// say what becomes of it.
    async fn merged_into_closed(
        &self,
        task: &Task,
        repo: &Path,
        pr: &Pr,
    ) -> Result<(), CaptainError> {
        let base = &pr.base_ref_name;
        if pr.state != "MERGED" || !is_task_branch(base) {
            return Ok(());
        }
        let Some(below) = self.last_pr(repo, base).await? else {
            return Ok(());
        };
        let now = self.store.query(|c| c.task_get(&task.id))?.task.task;
        if below.state != "CLOSED" || now.archived_at.is_some() {
            return Ok(());
        }
        let default = self.worktrees.default_branch(repo).await;
        let text = format!(
            "{} was merged into {base}, whose own PR was closed, so its work is not on {default}. To bring both there, reopen that PR and merge it: {}",
            pr.url, below.url
        );
        self.ask_offering(&now, &text, &[])
    }

    /// Opens another PR for the work of `task` when its merged one missed the default branch.
    pub(super) async fn catch_up(&self, task: &Task, repo: &Path) -> Result<(), CaptainError> {
        let branch = self.worktrees.branch_of(&task.id);
        let Some(pr) = self.last_pr(repo, &branch).await? else {
            return Ok(());
        };
        if !self.missed_main(repo, &pr).await? {
            return self.merged_into_closed(task, repo, &pr).await;
        }
        let now = self.store.query(|c| c.task_get(&task.id))?.task.task;
        if now.intent != TaskIntent::Done || now.archived_at.is_some() {
            return Ok(()); // It ships again when it is done.
        }
        let default = self.worktrees.default_branch(repo).await;
        let said = format!(
            "{} was merged into {}, whose own PR was merged before, so its work is not on {default}",
            pr.url, pr.base_ref_name
        );
        let mode = auto_pr(&self.rt.config);
        if mode == PullRequestMode::Off {
            return self.ask_offering(&now, &format!("{said}. It needs another PR."), &[]);
        }
        self.settled(&now.id).await;
        let fresh = self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(now.id.clone());
        if !fresh {
            return Ok(());
        }
        let noted = self.note(&now.id, format!("{said}. It gets another PR."));
        let out = match noted {
            Ok(()) => self.push_unit(&now, repo, mode).await.map(|_| ()),
            Err(e) => Err(e),
        };
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&now.id);
        out
    }
}
