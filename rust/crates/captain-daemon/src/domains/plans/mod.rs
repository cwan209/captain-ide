//! Plans (§5.5): Needs-you reviews of draft trees, the person's comments routed to whoever acts on
//! them, and plan checks.

pub mod check;
pub mod check_text;
pub mod comments;
mod levels;
pub(crate) mod mockup;
pub mod reshape;
pub mod reviews;

#[cfg(test)]
mod comments_tests;
#[cfg(test)]
mod planner_tests;

use std::collections::{HashMap, HashSet};

use captain_core::{Core, RunPurpose, RunRole, RunState, TaskIntent, TaskNode, TaskPhase};
use captain_protocol::CaptainError;

pub use check::PlanCheck;
pub use comments::CommentRouting;
pub use reshape::Reshape;
pub use reviews::PlanReviews;

use crate::domains::scheduler::last_planner;

/// The card text that names a review's "send back" action; the TUI matches it.
pub const PLAN_REVIEW_SEND_BACK: &str = "Send it back to Quoll";

pub(crate) fn is_live_node(n: &TaskNode) -> bool {
    n.task.archived_at.is_none() && n.task.intent != TaskIntent::Cancelled
}

/// The top-level task above `n` (itself for a root); None on a parent cycle.
pub(crate) fn top_of(nodes: &HashMap<String, TaskNode>, n: &TaskNode) -> Option<String> {
    let mut cur = Some(n);
    let mut seen = HashSet::new();
    while let Some(node) = cur {
        let Some(parent) = &node.task.parent_id else {
            return Some(node.task.id.clone());
        };
        if !seen.insert(node.task.id.clone()) {
            return None;
        }
        cur = nodes.get(parent);
    }
    None
}

/// A plan check still running on the tree holding `task_id`: its run id. Approving before it
/// reports left its findings to land on a plan already running (benchmark 12/21).
pub(crate) fn running_check(c: &Core, task_id: &str) -> Result<Option<String>, CaptainError> {
    let nodes = c.task_nodes()?;
    let Some(top) = nodes.get(task_id).and_then(|n| top_of(&nodes, n)) else {
        return Ok(None);
    };
    Ok(c.runs_active()?
        .into_iter()
        .find(|r| {
            r.run.purpose == Some(RunPurpose::PlanCheck)
                && r.run.state.is_live()
                && r.run
                    .task_id
                    .as_deref()
                    .and_then(|t| nodes.get(t))
                    .and_then(|n| top_of(&nodes, n))
                    .as_deref()
                    == Some(top.as_str())
        })
        .map(|r| r.run.id))
}

/// The live leader run writing the plan of the draft tree that holds `task_id` (Luke 12/21: a
/// draft tree's plan is written by its leader, not Captain). Reviews sent back, plan check
/// findings and the person's comments on that tree go to it; `None` leaves them with Captain.
pub(crate) fn planner(c: &Core, task_id: &str) -> Result<Option<String>, CaptainError> {
    let nodes = c.task_nodes()?;
    let Some(root) = nodes
        .get(task_id)
        .and_then(|n| top_of(&nodes, n))
        .and_then(|id| nodes.get(&id))
    else {
        return Ok(None);
    };
    if root.task.phase != TaskPhase::Draft || !is_live_node(root) {
        return Ok(None);
    }
    Ok(c.runs_active()?
        .into_iter()
        // One that waits to start is its planner too: in the second after a restart the plan it
        // was still writing went to the person as finished (a day with real Claude, 12/24).
        .find(|r| {
            r.run.role == RunRole::Leader
                && (r.run.state.is_live() || r.run.state == RunState::Queued)
                && r.run.task_id.as_deref() == Some(root.task.id.as_str())
        })
        .map(|r| r.run.id))
}

/// The leader that was writing the draft tree holding `task_id` when its run ended: a message
/// resumes it. `None` for a paused tree, which nothing starts, and where only Captain planned.
pub(crate) fn ended_planner(c: &Core, task_id: &str) -> Result<Option<String>, CaptainError> {
    let nodes = c.task_nodes()?;
    let root = nodes
        .get(task_id)
        .and_then(|n| top_of(&nodes, n))
        .and_then(|id| nodes.get(&id));
    let Some(root) = root.filter(|r| is_live_node(r) && r.task.intent != TaskIntent::Blocked)
    else {
        return Ok(None);
    };
    Ok(last_planner(c, &root.task.id)?.map(|r| r.id))
}
