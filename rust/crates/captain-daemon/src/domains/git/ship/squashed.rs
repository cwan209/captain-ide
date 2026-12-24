//! Which merged PRs a finished task's branch has commits of (`worktrees/squashed.rs`).

use std::path::Path;

use captain_core::Task;
use captain_protocol::CaptainError;

use super::ShipTrees;
use crate::domains::git::worktrees::{Landed, Restacked};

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
        let default = self.worktrees.default_branch(repo).await;
        let mut landed = Vec::new();
        let sharing = self.worktrees.sharing(repo, task, onto).await?;
        for branch in sharing.iter().take(MAX_BRANCHES) {
            for pr in self.merged_prs(repo, branch).await? {
                self.fetch_head(repo, &pr).await;
                // Somebody took it out again: whether this work goes without it is not git's call.
                if !matches!(self.taken_out(repo, &default, &pr).await, Ok(None)) {
                    return Ok(None);
                }
                if let Some(c) = pr.merge_commit {
                    landed.push(Landed {
                        head: pr.head_ref_oid,
                        became: c.oid,
                    });
                }
            }
        }
        if landed.is_empty() {
            return Ok(None);
        }
        self.worktrees
            .follow_landed(repo, task, onto, &landed)
            .await
            .map(Some)
    }
}
