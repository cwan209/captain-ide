//! One PR per subtask (`Task.pr_per_subtask`): what each subtask's PR is based on, and that the
//! top-level task opens none. Which commits a subtask's branch holds is `worktrees/pr_units.rs`.

use std::path::Path;
use std::sync::PoisonError;
use std::time::Duration;

use captain_core::domains::wiki::{Artifact, ArtifactListParams};
use captain_core::{Task, TaskIntent, TaskTreeParams};
use captain_protocol::{CaptainError, ErrorCode};

use super::ShipTrees;
use crate::domains::git::land::{NOTHING_NOTE, git_in, has_no_origin};
use crate::domains::git::worktrees::{NO_DEFAULT, OnBranch, describe_left_out};
use crate::domains::workspace_config::PullRequestMode;

pub(super) const PARENT_NOTE: &str =
    "No PR for this task itself: each of its subtasks has its own, as its plan says.";

/// How long a subtask waits for the PR below its own, which opens when that subtask is done: the
/// moment this one may start.
const BELOW_WAIT: Duration = Duration::from_secs(60);

/// What a PR is opened against.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct Base {
    pub branch: String,
    /// The PR (or the branch without one) this one is stacked on.
    pub below: Option<String>,
    /// Other subtasks' branches this one also contains.
    pub also: Vec<String>,
}

impl Base {
    /// What a reviewer must know before merging, on top of the PR text; empty when it stands alone.
    pub fn note(&self) -> String {
        let mut out = String::new();
        if let Some(below) = &self.below {
            out.push_str(&format_note(&format!(
                "Stacked on {below}: this PR shows only its own changes. Merge that one first; Quoll then points this one at the default branch."
            )));
        }
        if !self.also.is_empty() {
            out.push_str(&format_note(&format!(
                "It also contains the work of {}, and shows it until that is merged.",
                self.also.join(", ")
            )));
        }
        out
    }
}

fn format_note(s: &str) -> String {
    format!("> {s}\n\n")
}

impl ShipTrees {
    pub(super) async fn send(
        &self,
        task: &Task,
        repo: &str,
        mode: PullRequestMode,
    ) -> Result<Option<String>, CaptainError> {
        let repo_p = Path::new(repo);
        // Checked before it was verified too; but the person can accept or finish a task by hand.
        let left = self.worktrees.left_out(&task.id).await?;
        if !left.is_empty() {
            self.ask(
                task,
                &format!(
                    "Not merged or pushed: {}",
                    describe_left_out(task, &self.worktrees.branch_of(&task.id), &left)
                ),
            )?;
            return Ok(None);
        }
        if self.waits_for_submodule(task).await? {
            return Ok(None);
        }
        self.has_default(repo_p).await?;
        if task.parent_id.is_some() {
            return self.push_unit(task, repo_p, mode).await;
        }
        if !self.on_branch(task).await? {
            return Ok(None);
        }
        if self.units_have_prs(task, repo_p).await? {
            self.note(&task.id, PARENT_NOTE.to_owned())?;
            return Ok(None);
        }
        self.push(task, repo, mode).await
    }

    /// Without it git's own words reach the person: "bad revision '^refs/heads/HEAD'" (exploratory
    /// MR7 and G5, 12/23).
    pub(super) async fn has_default(&self, repo: &Path) -> Result<(), CaptainError> {
        if self.worktrees.default_ref(repo).await != NO_DEFAULT {
            return Ok(());
        }
        Err(CaptainError::new(
            ErrorCode::Conflict,
            format!(
                "{} has no main or master, and more than one other branch, so Quoll can't tell which one finished work goes into. Name it with `{} config init.defaultBranch <branch>`, then try again",
                repo.display(),
                git_in(repo)
            ),
        ))
    }

    /// Only the task's branch is delivered: work that is somewhere else gets a card instead. Its
    /// check looks too, but a person can set a task done without one.
    pub(super) async fn on_branch(&self, task: &Task) -> Result<bool, CaptainError> {
        let OnBranch::Stray(why) = self.worktrees.settle_branch(&task.id).await? else {
            return Ok(true);
        };
        self.ask(
            task,
            &format!(
                "It is not delivered: {why}. Put that work on the task's branch, then verify the task again: `capi task verify {}`.",
                task.id
            ),
        )?;
        Ok(false)
    }

    /// A finished subtask's own PR. With nowhere to push, its work lands with the whole tree.
    pub(super) async fn push_unit(
        &self,
        task: &Task,
        repo_p: &Path,
        mode: PullRequestMode,
    ) -> Result<Option<String>, CaptainError> {
        if has_no_origin(&self.worktrees, repo_p).await? {
            return Ok(None);
        }
        if !self.on_branch(task).await? {
            return Ok(None);
        }
        let branch = self.worktrees.branch_of(&task.id);
        for lower in self.worktrees.stacked_on(repo_p, task).await? {
            let below = self.worktrees.branch_of(&lower.id);
            if let Some(went) = self.went_into(repo_p, &below).await?
                && !self.restacked(task, &lower, repo_p, &went).await?
            {
                return Ok(None);
            }
        }
        let base = self.base_of(task, repo_p).await?;
        if !self.has_commits(repo_p, &branch, &base.branch).await? {
            self.note(
                &task.id,
                format!(
                    "{NOTHING_NOTE}{branch} has no commits beyond {}.",
                    base.branch
                ),
            )?;
            return Ok(None);
        }
        if !self.pushed(task, repo_p, &branch).await? {
            return Ok(None);
        }
        self.open_pr(task, repo_p, &branch, &base, mode).await
    }

    /// The branch a task's PR goes against: the default branch, or for a subtask with its own PR
    /// the branch of the subtask it waits for, until that one's PR is merged.
    pub(super) async fn base_of(&self, task: &Task, repo_p: &Path) -> Result<Base, CaptainError> {
        let default = self.worktrees.default_branch(repo_p).await;
        let mut base = Base::default();
        if self.worktrees.is_pr_unit(task)? {
            for below in self.worktrees.stacked_on(repo_p, task).await? {
                let mut branch = self.worktrees.branch_of(&below.id);
                self.settled(&below.id).await;
                if !self.has_commits(repo_p, &branch, &default).await? {
                    continue;
                }
                let went = self.went_into(repo_p, &branch).await?;
                if let Some(went) = &went {
                    branch.clone_from(&went.into);
                }
                if branch == default || branch == base.branch || base.also.contains(&branch) {
                    continue;
                }
                if base.below.is_some() {
                    base.also.push(branch);
                    continue;
                }
                let pr = self.pr_of(repo_p, &branch, "open").await?;
                // GitHub needs the base branch; without a PR it may not have been pushed.
                if pr.is_none()
                    && went.is_none()
                    && let Err(why) = self.push_branch(repo_p, &branch).await
                {
                    tracing::warn!(
                        task = task.id,
                        below = below.id,
                        why,
                        "no branch to stack on"
                    );
                    base.also.push(branch);
                    continue;
                }
                base.below = Some(pr.unwrap_or_else(|| branch.clone()));
                base.branch = branch;
            }
        }
        if base.below.is_none() {
            base.branch = default;
        }
        Ok(base)
    }

    /// Waits while `id`'s own PR is being opened.
    pub(super) async fn settled(&self, id: &str) {
        let end = tokio::time::Instant::now() + BELOW_WAIT;
        while tokio::time::Instant::now() < end
            && self
                .in_flight
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains(id)
        {
            tokio::time::sleep(Duration::from_millis(200)).await;
        }
    }

    /// The PRs on record for a task and everything below it.
    pub(super) fn prs_under(&self, id: &str) -> Result<Vec<Artifact>, CaptainError> {
        let p = ArtifactListParams {
            root_id: Some(id.to_owned()),
            kind: Some("pr".into()),
            ..ArtifactListParams::default()
        };
        self.store.query(|c| c.artifact_list(&p))
    }

    /// The top-level task's subtasks went out as PRs, so it opens none. Not so where there is no
    /// PR host: nothing went anywhere, and the tree lands as a whole.
    pub(super) async fn units_have_prs(
        &self,
        root: &Task,
        repo_p: &Path,
    ) -> Result<bool, CaptainError> {
        if root.pr_per_subtask != Some(true) || has_no_origin(&self.worktrees, repo_p).await? {
            return Ok(false);
        }
        let tree = self.store.query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: Some(root.id.clone()),
                depth: Some(1),
                ..TaskTreeParams::default()
            })
        })?;
        let split = tree
            .nodes
            .iter()
            .any(|n| n.task.id != root.id && n.task.intent != TaskIntent::Cancelled);
        if !split || self.worktrees.local_origin_dir(repo_p).await.is_none() {
            return Ok(split);
        }
        Ok(!self.prs_under(&root.id)?.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_note_names_what_to_merge_first() {
        assert_eq!(Base::default().note(), "");
        let b = Base {
            branch: "captain/t_1".into(),
            below: Some("https://github.com/a/b/pull/1".into()),
            also: vec!["captain/t_2".into()],
        };
        assert!(
            b.note()
                .starts_with("> Stacked on https://github.com/a/b/pull/1:")
        );
        assert!(b.note().contains("contains the work of captain/t_2"));
    }
}
