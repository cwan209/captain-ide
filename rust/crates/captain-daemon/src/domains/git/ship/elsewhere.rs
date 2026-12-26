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
struct Theirs {
    url: String,
    head_ref_name: String,
    head_ref_oid: String,
    base_ref_name: String,
}

fn was_in(url: &str, state: &str) -> String {
    format!("all of its work was in {url}, which is {state}")
}

impl ShipTrees {
    /// The PR, open or merged into `base`, that has everything `branch` has, and that in words. Not one
    /// of a task: a task stacked on this one has its commits too, and this one's PR is still to come.
    ///
    /// Merged ones count too: the person merged theirs while the task was still being checked, squashed
    /// so that its commits are not in `base`, and it got a second PR (exploratory test, 12/26).
    pub(super) async fn stands_in(
        &self,
        repo_p: &Path,
        branch: &str,
        base: &str,
    ) -> Result<Option<(String, String)>, CaptainError> {
        let opts = self.worktrees.git_options(repo_p);
        let tip = format!("refs/heads/{branch}");
        let tip = Box::pin(git(repo_p, &["rev-parse", "--verify", &tip], &opts)).await;
        if tip.code != 0 {
            return Ok(None);
        }
        let tip = tip.stdout.trim();
        for state in ["open", "merged"] {
            let fields = "url,headRefName,headRefOid,baseRefName";
            let args = [
                "pr", "list", "--state", state, "--json", fields, "--limit", "100",
            ];
            let Some(found) = gh_read::ask(&args, &self.gh(repo_p).await).await? else {
                return Ok(None);
            };
            let prs: Vec<Theirs> = serde_json::from_str(&found).unwrap_or_default();
            let theirs = |pr: &&Theirs| {
                !is_task_branch(&pr.head_ref_name) && (state == "open" || pr.base_ref_name == base)
            };
            for pr in prs.iter().filter(theirs) {
                let has = pr.head_ref_oid == tip || {
                    // Commits this repository has not fetched say nothing: then the PR is opened.
                    let args = ["merge-base", "--is-ancestor", tip, &pr.head_ref_oid];
                    Box::pin(git(repo_p, &args, &opts)).await.code == 0
                };
                if has {
                    let url = pr.url.clone();
                    let how = if state == "open" {
                        format!("{url}, which is open, has all of its work")
                    } else {
                        was_in(&url, state)
                    };
                    return Ok(Some((url, how)));
                }
            }
        }
        Ok(None)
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
            format!(
                "{branch} gets no PR of its own: {}.",
                was_in(url, &pr.state.to_lowercase())
            ),
        )?;
        Ok(true)
    }
}
