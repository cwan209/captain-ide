//! What the person approved with a plan holds for every task under it. A subtask's brief went
//! against a decision of the approved plan, its worker built the brief, and its verifier passed it:
//! neither had ever seen the decision, and the person found out by asking (real Claude, 12/24).

use std::collections::HashSet;

use super::find_plan;
use super::parts::{PlanDecision, one_line, opt_line};
use crate::Core;
use crate::Result;
use crate::model::TaskPhase;

fn line(d: &PlanDecision) -> String {
    let choice = one_line(&d.choice);
    match opt_line(d.question.as_ref()) {
        Some(q) => format!("- {q} → {choice}"),
        None => format!("- {choice}"),
    }
}

/// The section of a task's brief, or nothing.
pub(crate) fn section(lines: &[String]) -> Option<String> {
    (!lines.is_empty()).then(|| {
        format!(
            "## Decided with the person\n\nThe person approved these with the plan, so they hold for this task too, before anything its brief says. When the brief goes against one, or you find that one cannot be kept, do not choose yourself and do not only note it somewhere: ask before you build it (`capi ask create`). It stands until the person says otherwise.\n\n{}",
            lines.join("\n")
        )
    })
}

impl Core {
    /// The decisions of the approved plans of the task and of those above it, from the top down,
    /// a line each.
    pub fn plan_decided(&self, r: &str) -> Result<Vec<String>> {
        let mut at = Some(self.task_row(r)?.id);
        let mut seen = HashSet::new();
        let mut plans = Vec::new();
        while let Some(id) = at.filter(|id| seen.insert(id.clone())) {
            let task = self.task_row(&id)?;
            if task.phase == TaskPhase::Approved
                && let Some(parts) = find_plan(&self.conn, &id)?.and_then(|p| p.parts)
            {
                plans.push(parts.decisions);
            }
            at = task.parent_id;
        }
        Ok(plans.iter().rev().flatten().map(line).collect())
    }
}
