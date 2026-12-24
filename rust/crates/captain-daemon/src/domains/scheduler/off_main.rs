//! A merge that did not bring the work to the default branch. Of two stacked PRs merged one right
//! after the other, the upper one goes into a branch that is merged already. GitHub says "merged" of
//! both, and `git/ship/missed.rs` opens another PR for the upper one. The task that waited for it
//! started before that one was there, without the work (exploratory HS156, 12/24).

use std::path::Path;

use captain_core::Core;
use captain_protocol::CaptainError;

use super::Scheduler;
use super::after_merge::{prs_of, prs_under};
use crate::domains::git::worktrees::is_task_branch;
use crate::domains::sources::github_pr::split_ref;
use crate::domains::sources::pr_checks::last_seen;
use crate::domains::sources::pr_status::PrStatus;

/// A PR that was merged into the branch of another task.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Step {
    repo: String,
    into: String,
    /// The commit that the merge made there.
    made: String,
    /// What the merged PRs of that branch had last: one of them has to have it.
    heads: Vec<String>,
}

/// The newest merged PR of each task in `prs`: another one after it brings the same branch again.
fn newest(
    c: &Core,
    prs: Vec<(String, String)>,
) -> Result<Vec<(String, u64, PrStatus)>, CaptainError> {
    let mut out: Vec<(String, u64, PrStatus)> = Vec::new();
    for (key, owner) in prs {
        let Some(pr) = last_seen(c, &key)?.filter(|s| s.state == "MERGED") else {
            continue;
        };
        let number = split_ref(&key).map_or(0, |(_, _, n)| n);
        match out.iter_mut().find(|(o, _, _)| *o == owner) {
            Some(had) if had.1 < number => *had = (owner, number, pr),
            Some(_) => {}
            None => out.push((owner, number, pr)),
        }
    }
    Ok(out)
}

/// The merges into other tasks' branches that the work of `task` went through.
pub(super) fn steps(c: &Core, task: &str) -> Result<Vec<Step>, CaptainError> {
    let (mut out, mut past) = (Vec::new(), Vec::new());
    let mut next = newest(c, prs_of(c, task)?)?;
    while let Some((owner, _, pr)) = next.pop() {
        if past.contains(&owner) || pr.merge_sha.is_empty() || !is_task_branch(&pr.base_ref) {
            continue;
        }
        past.push(owner);
        let Some(tree) = (c.worktrees_all()?.into_iter()).find(|w| w.branch == pr.base_ref) else {
            continue;
        };
        let below = prs_under(c, &tree.task_id)?;
        let mut heads = Vec::new();
        for (key, _) in &below {
            let seen = last_seen(c, key)?.filter(|s| s.state == "MERGED");
            heads.extend(seen.map(|s| s.head_sha));
        }
        out.push(Step {
            repo: tree.repo,
            into: pr.base_ref,
            made: pr.merge_sha,
            heads,
        });
        next.extend(newest(c, below)?);
    }
    Ok(out)
}

impl Scheduler {
    /// Whether a merged PR that `task` counts on went into a branch after that one was merged.
    pub(super) async fn off_main(&self, task: &str) -> Result<bool, CaptainError> {
        let Some(trees) = &self.worktrees else {
            return Ok(false);
        };
        for s in self.store.query(|c| steps(c, task))? {
            let repo = Path::new(&s.repo);
            if trees
                .merged_too_late(repo, &s.into, &s.made, &s.heads)
                .await
            {
                return Ok(true);
            }
        }
        Ok(false)
    }
}
