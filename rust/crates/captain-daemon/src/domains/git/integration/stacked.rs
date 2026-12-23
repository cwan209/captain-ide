//! A finished subtask with its own PR is changed again, and finished subtasks are stacked on it.
//! The tree's branch has the old one and theirs, so the change can conflict there. That looked like
//! two PRs whose order somebody must decide; a leader picked the wrong one and merged the upper PRs
//! into the lower (real use, 12/23). The order is settled: the upper one takes the change in.

use std::path::Path;

use captain_core::{Task, TaskIntent, TaskTreeParams};
use captain_protocol::CaptainError;

use super::Integration;
use crate::domains::git::ship::again::delivered;
use crate::domains::git::worktrees::{MergeProblem, branch_of};

/// What a conflict of a subtask with its own PR is about.
pub(super) enum Above {
    /// Its PR is merged, so nothing is left to order: those that conflict with it on GitHub are
    /// looked after there.
    Settled,
    /// Nothing stacked on it.
    Nothing,
    /// A subtask stacked on it that is being worked on: it is looked at again when that finishes.
    Busy,
    /// A finished one, which has to take the change in.
    Conflicts(MergeProblem),
}

impl Integration {
    /// The conflict `p` as one of the subtask above it, which is where it is resolved.
    pub(super) async fn above(&self, p: &MergeProblem) -> Result<Above, CaptainError> {
        let lower = self.store.query(|c| c.task_get(&p.task_id))?.task.task;
        let Some(rec) = self.store.query(|c| c.worktree_for_task(&lower.id))? else {
            return Ok(Above::Nothing);
        };
        let repo = Path::new(&rec.repo);
        if delivered(&self.worktrees, repo, &p.branch).await {
            return Ok(Above::Settled);
        }
        let from = format!("refs/heads/{}", p.branch);
        let mut settled = false;
        for (upper, on) in self.stack_above(repo, &lower).await? {
            let branch = branch_of(&upper.id);
            let into = format!("refs/heads/{branch}");
            let tried = self
                .worktrees
                .merged_commit(repo, &into, &from, None, "try")
                .await?;
            if let Err(conflicts) = tried {
                // Finished: taking the change in would open another PR for it, with this one's work
                // inside.
                if delivered(&self.worktrees, repo, &branch).await {
                    settled = true;
                    continue;
                }
                if upper.intent != TaskIntent::Done {
                    return Ok(Above::Busy);
                }
                // The one right below it, once that has the change.
                let mut into = p.branch.clone();
                for below in on.iter().map(|t| branch_of(&t.id)) {
                    let at = format!("refs/heads/{below}");
                    if self.worktrees.is_ancestor(repo, &from, &at).await {
                        into = below;
                        break;
                    }
                }
                return Ok(Above::Conflicts(MergeProblem {
                    task_id: upper.id,
                    branch,
                    into,
                    conflicts,
                    ..p.clone()
                }));
            }
        }
        // One of them has the change, or got it while git was asked: it comes along with that one.
        if self.worktrees.taken_in(repo, p).await? {
            return Ok(Above::Busy);
        }
        Ok(if settled {
            Above::Settled
        } else {
            Above::Nothing
        })
    }

    /// The subtasks stacked on `lower`, directly or on one another, nearest first, each with what
    /// it is stacked on.
    async fn stack_above(
        &self,
        repo: &Path,
        lower: &Task,
    ) -> Result<Vec<(Task, Vec<Task>)>, CaptainError> {
        let tree = self.store.query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: lower.parent_id.clone(),
                depth: Some(1),
                ..TaskTreeParams::default()
            })
        })?;
        let mut left = Vec::new();
        for t in tree.nodes.into_iter().map(|n| n.task) {
            if t.parent_id == lower.parent_id && t.id != lower.id && t.archived_at.is_none() {
                let on = self.worktrees.stacked_on(repo, &t).await?;
                left.push((t, on));
            }
        }
        let mut found = vec![(lower.clone(), Vec::new())];
        let mut at = 0;
        while let Some(below) = found.get(at).map(|(t, _)| t.id.clone()) {
            let (on_it, others): (Vec<_>, Vec<_>) = left
                .into_iter()
                .partition(|(_, on): &(Task, Vec<Task>)| on.iter().any(|t| t.id == below));
            left = others;
            found.extend(on_it);
            at += 1;
        }
        found.remove(0);
        Ok(found)
    }
}
