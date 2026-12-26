//! Work that a PR of somebody else's branch has already. A task was to add to the person's own
//! PR, and they pushed its commit there themselves; its own branch then got a second PR with the same
//! work, which nobody had asked for (real Claude, 12/26).

use std::path::Path;

use captain_core::Task;
use captain_protocol::CaptainError;
use serde::Deserialize;

use super::again::Pr;
use super::{ShipTrees, gh_read};
use crate::domains::git::cmd::git;
use crate::domains::git::worktrees::is_task_branch;
use crate::domains::subscriptions::pr_links::record_pr;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Named {
    head_ref_name: String,
    #[serde(flatten)]
    pr: Pr,
}

/// The note on a task whose work is all in a PR that no task made.
pub(super) fn none_of_its_own(branch: &str, url: &str, state: &str) -> String {
    let was = if state == "open" { "is" } else { "was" };
    format!("{branch} gets no PR of its own: all of its work {was} in {url}, which is {state}.")
}

impl ShipTrees {
    /// The PR that has everything `branch` has: an open one, or one that is merged into `base`. The
    /// person may merge theirs before the task is checked. It then got a second PR, and what waited
    /// for the merge waited for that one (black-box suite, 12/26). Not one of a task: a task stacked
    /// on this one has its commits too, and this one's PR is still to come.
    pub(super) async fn stands_in(
        &self,
        repo_p: &Path,
        branch: &str,
        base: &str,
    ) -> Result<Option<Pr>, CaptainError> {
        let opts = self.worktrees.git_options(repo_p);
        let tip = format!("refs/heads/{branch}");
        let tip = Box::pin(git(repo_p, &["rev-parse", "--verify", &tip], &opts)).await;
        if tip.code != 0 {
            return Ok(None);
        }
        let tip = tip.stdout.trim();
        // In this order, one that is merged between the two is in the second.
        for state in ["open", "merged"] {
            for pr in self.others(repo_p, state).await? {
                let has = pr.head_ref_oid == tip || {
                    // Commits this repository has not fetched say nothing: then the PR is opened.
                    let args = ["merge-base", "--is-ancestor", tip, &pr.head_ref_oid];
                    Box::pin(git(repo_p, &args, &opts)).await.code == 0
                };
                if has && (pr.state == "OPEN" || self.is_still_in(repo_p, base, &pr).await?) {
                    return Ok(Some(pr));
                }
            }
        }
        Ok(None)
    }

    /// Whether the merged `pr` went into `base`, and nobody took it out again.
    async fn is_still_in(&self, repo_p: &Path, base: &str, pr: &Pr) -> Result<bool, CaptainError> {
        if pr.base_ref_name != base {
            return Ok(false);
        }
        // The merge may be newer than what this repository knows of it.
        self.worktrees.fetch_branch(repo_p, base).await?;
        Ok(matches!(self.taken_out(repo_p, base, pr).await, Ok(None)))
    }

    /// The newest PRs in `state` that no task made.
    async fn others(&self, repo_p: &Path, state: &str) -> Result<Vec<Pr>, CaptainError> {
        let fields =
            "number,url,state,headRefName,headRefOid,baseRefName,mergeCommit,isCrossRepository";
        let args = [
            "pr", "list", "--state", state, "--json", fields, "--limit", "100",
        ];
        let Some(found) = gh_read::ask(&args, &self.gh(repo_p).await).await? else {
            return Ok(Vec::new());
        };
        let found: Vec<Named> = serde_json::from_str(&found).unwrap_or_default();
        let theirs = found
            .into_iter()
            .filter(|n| !is_task_branch(&n.head_ref_name));
        Ok(theirs.map(|n| n.pr).collect())
    }

    /// Whether the person's PR at `url`, which the task's commits went to, was merged or closed with
    /// all of `branch` in it. It was merged half a minute before the task ended, and the task got a
    /// second PR with the same work (real Claude, 12/26).
    pub(super) async fn ended_with_it(
        &self,
        task: &Task,
        repo_p: &Path,
        branch: &str,
        url: &str,
    ) -> Result<bool, CaptainError> {
        let fields = "number,url,state,headRefOid,baseRefName,mergeCommit,isCrossRepository";
        let args = ["pr", "view", url, "--json", fields];
        let Some(found) = gh_read::ask(&args, &self.gh(repo_p).await).await? else {
            return Ok(false);
        };
        let Ok(pr) = serde_json::from_str::<Pr>(&found) else {
            tracing::warn!(url, "gh pr view answered something else");
            return Ok(false);
        };
        if pr.state == "OPEN" {
            return Ok(false);
        }
        self.fetch_head(repo_p, &pr).await;
        let tip = format!("refs/heads/{branch}");
        if !self
            .worktrees
            .is_ancestor(repo_p, &tip, &pr.head_ref_oid)
            .await
        {
            return Ok(false);
        }
        record_pr(&self.store, &task.id, url);
        self.note(
            &task.id,
            none_of_its_own(branch, url, &pr.state.to_lowercase()),
        )?;
        Ok(true)
    }
}
