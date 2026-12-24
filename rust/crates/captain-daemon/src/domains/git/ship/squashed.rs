//! PRs that build on each other, squashed one by one (`worktrees/squashed.rs`): which merged PRs a
//! finished task's branch has commits of, and what to do about it.

use std::path::Path;
use std::sync::PoisonError;

use captain_core::{Task, TaskIntent};
use captain_protocol::CaptainError;

use super::recheck::UNCHECKED;
use super::{ShipTrees, auto_pr, has_no_origin};
use crate::domains::git::worktrees::{Landed, Restacked};
use crate::domains::workspace_config::PullRequestMode;

/// Each costs a question to GitHub.
const MAX_BRANCHES: usize = 20;

impl ShipTrees {
    /// Merges `onto` into the branch of `task` with what GitHub knows of the merged PRs whose
    /// commits it has. `None`: it has no such commits, and an ordinary merge is right.
    pub(super) async fn past_squashes(
        &self,
        task: &Task,
        repo: &Path,
        onto: &str,
    ) -> Result<Option<Restacked>, CaptainError> {
        let landed = self.merged_below(task, repo, onto).await?;
        if landed.is_empty() {
            return Ok(None);
        }
        self.worktrees
            .follow_landed(repo, task, onto, &landed)
            .await
            .map(Some)
    }

    async fn merged_below(
        &self,
        task: &Task,
        repo: &Path,
        onto: &str,
    ) -> Result<Vec<Landed>, CaptainError> {
        let default = self.worktrees.default_branch(repo).await;
        let mut landed = Vec::new();
        let sharing = self.worktrees.sharing(repo, task, onto).await?;
        for branch in sharing.iter().take(MAX_BRANCHES) {
            for pr in self.merged_prs(repo, branch).await? {
                self.fetch_head(repo, &pr).await;
                // Somebody took it out again: whether this work goes without it is not git's call.
                if !matches!(self.taken_out(repo, &default, &pr).await, Ok(None)) {
                    return Ok(Vec::new());
                }
                if let Some(c) = pr.merge_commit {
                    landed.push(Landed {
                        head: pr.head_ref_oid,
                        became: c.oid,
                    });
                }
            }
        }
        Ok(landed)
    }

    /// The PR of `lower` was merged: the finished ones with its commits are looked at now, before
    /// anybody merges them.
    pub(super) async fn above_landed(&self, lower: &Task, repo: &Path) -> Result<(), CaptainError> {
        let (_, onto) = self.worktrees.fetch_default(repo).await?;
        for branch in self.worktrees.sharing(repo, lower, &onto).await? {
            if let Some(id) = self.task_of(Some(&branch))?
                && id != lower.id
            {
                self.lands_right(&id).await?;
            }
        }
        Ok(())
    }

    /// After every way a finished task's work goes out, not only the first: a PR below it can have
    /// been squashed while the task was open, or while the network was away (exploratory test, 12/24).
    pub(super) async fn look_how_it_lands(&self, id: &str) {
        if let Err(e) = self.lands_right(id).await {
            tracing::error!(task = id, error = %e, "could not tell how a finished task's PR lands");
        }
    }

    /// Brings the default branch into the finished task `id` when its open PR has commits that were
    /// squashed below it and would not land as it should. GitHub says so only where that conflicts.
    pub(super) async fn lands_right(&self, id: &str) -> Result<(), CaptainError> {
        let is_done = |t: &Task| t.intent == TaskIntent::Done && t.archived_at.is_none();
        let Ok(got) = self.store.query(|c| c.task_get(id)) else {
            return Ok(()); // Another home's task.
        };
        let task = got.task.task;
        let Some(rec) = self.store.query(|c| c.worktree_for_task(id))? else {
            return Ok(());
        };
        let (repo, branch) = (Path::new(&rec.repo), self.worktrees.branch_of(id));
        if !is_done(&task)
            || auto_pr(&self.rt.config) == PullRequestMode::Off
            || has_no_origin(&self.worktrees, repo).await?
        {
            return Ok(());
        }
        let (default, onto) = self.worktrees.fetch_default(repo).await?;
        // Its own earlier PR is `past_pr`'s.
        let sharing = self.worktrees.sharing(repo, &task, &onto).await?;
        if sharing.iter().all(|b| *b == branch) {
            return Ok(());
        }
        let last = self.last_pr(repo, &branch).await?;
        if !last.is_some_and(|p| p.state == "OPEN" && p.base_ref_name == default) {
            return Ok(());
        }
        let landed = self.merged_below(&task, repo, &onto).await?;
        if landed.is_empty() {
            return Ok(());
        }
        self.settled(id).await;
        let busy = || {
            self.in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
        };
        if !busy().insert(id.to_owned()) {
            return Ok(());
        }
        let out = self.land_right(&task, repo, &onto, &landed).await;
        busy().remove(id);
        out
    }

    async fn land_right(
        &self,
        task: &Task,
        repo: &Path,
        onto: &str,
        landed: &[Landed],
    ) -> Result<(), CaptainError> {
        let branch = self.worktrees.branch_of(&task.id);
        let default = self.worktrees.default_branch(repo).await;
        // First what somebody pushed to it.
        if !self.pushed(task, repo, &branch).await?
            || !self
                .worktrees
                .lands_wrongly(repo, task, onto, landed)
                .await?
        {
            return Ok(());
        }
        let done = self
            .worktrees
            .follow_landed(repo, task, onto, landed)
            .await?;
        if done == Restacked::Done && self.pushed(task, repo, &branch).await? {
            self.note(
                &task.id,
                format!(
                    "A PR that its own builds on was squashed: merged {default} in and pushed, so that nothing lands twice. {UNCHECKED}"
                ),
            )?;
        }
        Ok(())
    }
}
