//! Which branch is a task's. The worktree record says so, not the name: a branch keeps the name it
//! was made with, whatever Captain calls new ones.

use super::Worktrees;

const PREFIX: &str = "captain/";

/// What branches were called before they had readable names, and what a task without a branch
/// answers to: no such branch exists then.
fn by_id(task_id: &str) -> String {
    format!("{PREFIX}{task_id}")
}

/// A branch some Captain made for a task, also one of another home or of a deleted task.
#[must_use]
pub fn is_task_branch(name: &str) -> bool {
    name.strip_prefix(PREFIX).is_some_and(|n| !n.is_empty()) && !super::is_trial_branch(name)
}

impl Worktrees {
    /// The task's branch, whether it is there or not. Reads the store: never from inside a query.
    #[must_use]
    pub fn branch_of(&self, task_id: &str) -> String {
        match self.record_of(task_id) {
            Ok(Some(rec)) => rec.branch,
            Ok(None) => by_id(task_id),
            Err(e) => {
                tracing::warn!(task = task_id, error = %e, "could not look up the task's branch");
                by_id(task_id)
            }
        }
    }
}
