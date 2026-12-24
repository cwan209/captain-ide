//! Where the work of a merged PR is. A person can merge the middle one of three stacked PRs first:
//! it goes into the branch of the one below, which is not on the default branch yet. The one above
//! was then brought onto the default branch, and the files it builds on dropped out of it as
//! "merged" (random test, 12/24).

use std::path::Path;

use captain_core::Task;
use captain_protocol::CaptainError;

use super::ShipTrees;
use crate::domains::git::worktrees::is_task_branch;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct WentInto {
    /// The branch that has the work now: the default one, or another task's.
    pub into: String,
    /// The branches it went through, its own first.
    pub through: Vec<String>,
    /// The last commit of each of their merged PRs.
    pub heads: Vec<String>,
}

impl ShipTrees {
    /// `None`: `branch` has no merged PR.
    pub(super) async fn went_into(
        &self,
        repo: &Path,
        branch: &str,
    ) -> Result<Option<WentInto>, CaptainError> {
        let Some(mut pr) = self.merged_pr(repo, branch).await? else {
            return Ok(None);
        };
        let mut went = WentInto {
            into: branch.to_owned(),
            through: Vec::new(),
            heads: Vec::new(),
        };
        loop {
            self.fetch_head(repo, &pr).await;
            let from = std::mem::replace(&mut went.into, pr.base_ref_name.clone());
            went.heads.push(pr.head_ref_oid.clone());
            went.through.push(from.clone());
            if !is_task_branch(&went.into) || went.through.contains(&went.into) {
                went.into = self.worktrees.default_branch(repo).await;
                return Ok(Some(went));
            }
            let Some(below) = self.merged_pr(repo, &went.into).await? else {
                return Ok(Some(went));
            };
            if self.missed_main(repo, &pr).await? {
                // Merged after the one below was: only another PR brings it further, that one's or
                // its own (`missed.rs`).
                let again = self.last_pr(repo, &went.into).await?;
                if again.is_none_or(|p| p.state != "OPEN") {
                    went.into = from;
                }
                return Ok(Some(went));
            }
            pr = below;
        }
    }

    /// The commit that `upper` left the merged PRs at: of the last one whose work it has already,
    /// else of the one right below it.
    pub(super) async fn left_at<'a>(
        &self,
        repo: &Path,
        upper: &Task,
        went: &'a WentInto,
    ) -> Option<&'a str> {
        let tip = format!("refs/heads/{}", self.worktrees.branch_of(&upper.id));
        for head in went.heads.iter().rev() {
            if self.worktrees.is_ancestor(repo, head, &tip).await {
                return Some(head);
            }
        }
        went.heads.first().map(String::as_str)
    }
}
