//! Work that an open PR of somebody else's branch has already. A task was to add to the person's own
//! PR, and they pushed its commit there themselves; its own branch then got a second PR with the same
//! work, which nobody had asked for (real Claude, 12/26).

use std::path::Path;

use captain_protocol::CaptainError;
use serde::Deserialize;

use super::{ShipTrees, gh_read};
use crate::domains::git::cmd::git;
use crate::domains::git::worktrees::is_task_branch;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Open {
    url: String,
    head_ref_name: String,
    head_ref_oid: String,
}

impl ShipTrees {
    /// The open PR that has everything `branch` has. Not one of a task: a task stacked on this one
    /// has its commits too, and this one's PR is still to come.
    pub(super) async fn stands_in(
        &self,
        repo_p: &Path,
        branch: &str,
    ) -> Result<Option<String>, CaptainError> {
        let opts = self.worktrees.git_options(repo_p);
        let tip = format!("refs/heads/{branch}");
        let tip = Box::pin(git(repo_p, &["rev-parse", "--verify", &tip], &opts)).await;
        if tip.code != 0 {
            return Ok(None);
        }
        let tip = tip.stdout.trim();
        let args = [
            "pr",
            "list",
            "--state",
            "open",
            "--json",
            "url,headRefName,headRefOid",
            "--limit",
            "100",
        ];
        let Some(found) = gh_read::ask(&args, &self.gh(repo_p).await).await? else {
            return Ok(None);
        };
        let open: Vec<Open> = serde_json::from_str(&found).unwrap_or_default();
        for pr in open.iter().filter(|pr| !is_task_branch(&pr.head_ref_name)) {
            let has = pr.head_ref_oid == tip || {
                // Commits this repository has not fetched say nothing: then the PR is opened.
                let args = ["merge-base", "--is-ancestor", tip, &pr.head_ref_oid];
                Box::pin(git(repo_p, &args, &opts)).await.code == 0
            };
            if has {
                return Ok(Some(pr.url.clone()));
            }
        }
        Ok(None)
    }
}
