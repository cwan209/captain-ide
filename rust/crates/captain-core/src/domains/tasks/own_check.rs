//! Which finished tasks a verifier checks (`Task.verify`; Luke 12/25: only what matters, and once
//! at the end). 44 checks of one website found two small faults and raised three false alarms.

use crate::model::{Task, TaskVerify};
use crate::{Core, Result};

impl Core {
    /// Whether a verifier checks `task` by itself. What leaves the tree always is: the main task,
    /// and one with a PR of its own, which is out before the main task's check. `every`: the
    /// repository's default, for a tree where nobody chose.
    pub fn has_own_check(&self, task: &Task, every: bool) -> Result<bool> {
        if task.parent_id.is_none() || task.verify == Some(TaskVerify::Own) {
            return Ok(true);
        }
        let mut at = task.clone();
        loop {
            if at.verify == Some(TaskVerify::All) {
                return Ok(true);
            }
            let Some(above) = &at.parent_id else {
                break;
            };
            at = self.task_row(above)?;
        }
        Ok((every && at.verify.is_none()) || self.is_pr_unit(task)?)
    }
}
