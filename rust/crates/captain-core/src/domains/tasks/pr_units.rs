//! Which tasks go out as their own PR (`Task.pr_per_subtask`). With the flag on the top-level task
//! each of its subtasks does. A plan in layers has its PRs one layer further down: a subtask that
//! carries the flag too is a part, which only groups, and each of its subtasks has a PR instead.

use std::collections::HashMap;

use crate::model::Task;
use crate::{Core, Result};

impl Core {
    /// `task` has a PR of its own.
    pub fn is_pr_unit(&self, task: &Task) -> Result<bool> {
        if !self.splits_prs_above(task)? {
            return Ok(false);
        }
        Ok(!self.is_pr_part(task)?)
    }

    /// `task` is a subtask that groups others with PRs of their own. The flag alone does not make
    /// it one: without a subtask it does the work itself, which would go out nowhere.
    pub fn is_pr_part(&self, task: &Task) -> Result<bool> {
        if task.pr_per_subtask != Some(true) || !self.splits_prs_above(task)? {
            return Ok(false);
        }
        Ok(self
            .task_nodes()?
            .values()
            .any(|n| n.task.parent_id.as_deref() == Some(&task.id)))
    }

    /// Every task above `task` has the flag.
    fn splits_prs_above(&self, task: &Task) -> Result<bool> {
        let mut at = task.parent_id.clone();
        let below = at.is_some();
        while let Some(id) = at {
            let above = self.task_row(&id)?;
            if above.pr_per_subtask != Some(true) {
                return Ok(false);
            }
            at = above.parent_id;
        }
        Ok(below)
    }

    /// The tasks with their own PR at or under `id`, in the order of their ids. A task inside one
    /// of them stands for that one.
    pub fn pr_units_of(&self, id: &str) -> Result<Vec<Task>> {
        let nodes = self.task_nodes()?;
        let mut kids: HashMap<&str, Vec<&Task>> = HashMap::new();
        for n in nodes.values() {
            if let Some(p) = &n.task.parent_id {
                kids.entry(p).or_default().push(&n.task);
            }
        }
        let mut at = Some(self.task_row(id)?);
        while let Some(t) = at {
            if self.is_pr_unit(&t)? {
                return Ok(vec![t]);
            }
            at = match &t.parent_id {
                Some(p) => Some(self.task_row(p)?),
                None => None,
            };
        }
        let mut left = vec![self.task_row(id)?];
        let mut units = Vec::new();
        while let Some(t) = left.pop() {
            for kid in kids.get(t.id.as_str()).into_iter().flatten() {
                if self.is_pr_unit(kid)? {
                    units.push((*kid).clone());
                } else if self.is_pr_part(kid)? {
                    left.push((*kid).clone());
                }
            }
        }
        units.sort_by(|a, b| a.id.cmp(&b.id));
        Ok(units)
    }
}
