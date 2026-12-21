//! Plans (§5.5): Needs-you reviews of draft trees, the person's comments routed to whoever acts on
//! them, and plan checks.

pub mod check;
pub mod comments;
pub mod reviews;

#[cfg(test)]
mod comments_tests;

use std::collections::{HashMap, HashSet};

use captain_core::{TaskIntent, TaskNode};

pub use check::PlanCheck;
pub use comments::CommentRouting;
pub use reviews::PlanReviews;

/// The card text that names a review's "send back" action; the TUI matches it.
pub const PLAN_REVIEW_SEND_BACK: &str = "Send it back to Captain";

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
