//! Two stacked PRs merged one right after the other. The upper one goes against the lower one's
//! branch until the daemon hears of the first merge and points it at the default branch. Merged
//! before that, GitHub puts it into a branch that is merged already, says "merged", and the work
//! reaches nobody.

use std::path::Path;
use std::sync::PoisonError;

use captain_core::{Task, TaskIntent};
use captain_protocol::CaptainError;

use super::again::Pr;
use super::{ShipTrees, auto_pr, is_offline};
use crate::domains::git::cmd::git;
use crate::domains::git::worktrees::is_task_branch;
use crate::domains::workspace_config::PullRequestMode;

impl ShipTrees {
    /// `pr` was merged into the branch of another task's PR after that one was merged. `false` also
    /// when git cannot tell; an error when the network is away, so that it is asked again.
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
        match self.worktrees.fetch_branch(repo, base).await {
            Ok(_) => {}
            Err(e) if is_offline(&e.body.message) => return Err(e),
            Err(_) => return Ok(false),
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

    /// The open PR of the branch that `pr`, the last one of `branch`, was merged into, when it brings
    /// all of `branch` along. With three stacked PRs merged in a row the second gets another PR, and
    /// that one has the third's work too; the third got one as well (real Claude, 12/24).
    pub(super) async fn carried_by(
        &self,
        repo: &Path,
        branch: &str,
        pr: &Pr,
    ) -> Result<Option<String>, CaptainError> {
        let base = &pr.base_ref_name;
        let Some(made) = pr.merge_commit.as_ref().filter(|_| is_task_branch(base)) else {
            return Ok(None);
        };
        let Some(open) = self
            .last_pr(repo, base)
            .await?
            .filter(|p| p.state == "OPEN")
        else {
            return Ok(None);
        };
        let Ok(head) = self.worktrees.fetch_branch(repo, base).await else {
            return Ok(None);
        };
        self.fetch_head(repo, pr).await;
        let opts = self.worktrees.git_options(repo);
        let inside = ["merge-base", "--is-ancestor", &made.oid, &head];
        if Box::pin(git(repo, &inside, &opts)).await.code != 0 {
            return Ok(None);
        }
        // Work from after it was merged is in no PR. The default branch may have been merged in.
        let default = self.worktrees.default_branch(repo).await;
        let since = [
            "rev-list".to_owned(),
            "--no-merges".to_owned(),
            format!("refs/heads/{branch}"),
            format!("^{}", pr.head_ref_oid),
            format!("^{}", self.worktrees.branch_ref(repo, &default).await),
        ];
        let since: Vec<&str> = since.iter().map(String::as_str).collect();
        let since = Box::pin(git(repo, &since, &opts)).await;
        Ok((since.code == 0 && since.stdout.trim().is_empty()).then_some(open.url))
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
        // The one below goes first: when it gets another PR too, that may bring this work along.
        for below in self.worktrees.stacked_on(repo, &now).await? {
            Box::pin(self.catch_up(&below, repo)).await?;
            self.settled(&below.id).await;
        }
        if let Some(url) = self.carried_by(repo, &branch, &pr).await? {
            return self.note(
                &now.id,
                format!(
                    "{} was merged into {}: its work is in {url} now and needs no PR of its own.",
                    pr.url, pr.base_ref_name
                ),
            );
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
        // The task above may have asked for the same meanwhile.
        if self
            .last_pr(repo, &branch)
            .await?
            .is_some_and(|p| p.state == "OPEN")
        {
            return Ok(());
        }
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
