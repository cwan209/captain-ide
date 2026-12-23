//! Work of a subtask that ends after its tree was marked done (exploratory C27, 12/23). The tree was
//! looked at when the person ticked it off; what its subtasks were still doing was merged into its
//! branch later and stayed there: no PR, no card. So the tree is looked at again.

use captain_core::TaskIntent;
use captain_protocol::CaptainError;

use super::ShipTrees;

impl ShipTrees {
    /// The tasks above a done subtask, nearest first, when all of them are done already and its
    /// work goes out with the top one. Empty otherwise: the open one above it delivers it later.
    fn done_above(&self, task_id: &str) -> Result<Vec<String>, CaptainError> {
        let mut at = self.store.query(|c| c.task_row(task_id))?;
        let mut above = Vec::new();
        while let Some(parent) = at.parent_id.clone() {
            if at.intent != TaskIntent::Done || self.worktrees.is_pr_unit(&at)? {
                return Ok(Vec::new());
            }
            at = self.store.query(|c| c.task_row(&parent))?;
            above.push(parent);
        }
        let stands = at.intent == TaskIntent::Done && at.archived_at.is_none();
        Ok(if stands { above } else { Vec::new() })
    }

    /// Whether something has to go out now that `task_id` is done. An error counts too: a stopping
    /// daemon can't read its store any more, and the next one looks again.
    pub(super) fn has_to_go(&self, task_id: &str) -> bool {
        !matches!(self.finished_tree(task_id), Ok(None))
            || self.done_above(task_id).map_or(true, |a| !a.is_empty())
    }

    /// Brings the work of a subtask into the done tree above it, and ships or offers that again.
    pub(super) async fn arrived(&self, task_id: &str) -> Result<(), CaptainError> {
        let above = self.done_above(task_id)?;
        let Some(top) = above.last() else {
            return Ok(());
        };
        for parent in &above {
            // What does not merge is told by the integration domain, which merges it as well.
            self.worktrees.integrate(parent).await?;
        }
        self.ship(top).await?;
        self.saved.forget(task_id);
        Ok(())
    }
}

#[cfg(test)]
#[path = "arrived_tests.rs"]
mod tests;
