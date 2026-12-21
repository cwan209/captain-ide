//! A short list of the open top-level tasks and the person's open asks, put in front of the
//! person's message when it changed since Captain last saw it. News is pushed per event and a
//! missed kind is lost silently (a deleted tree stayed live work in Captain's head, 12/21); this
//! is what Captain checks its memory against.

use std::collections::HashMap;
use std::fmt::Write as _;

use captain_core::{DisplayState, TaskNode};

use crate::run_control::short_id;

/// Beyond this many open top-level tasks the rest is a count: the list costs tokens every time it
/// changes, and `capi task tree` has the whole of it.
const MAX_ROWS: usize = 15;

#[must_use]
#[allow(clippy::implicit_hasher)]
pub fn task_digest(nodes: &HashMap<String, TaskNode>, asks_for_person: usize) -> String {
    let mut open: Vec<&TaskNode> = nodes
        .values()
        .filter(|n| n.task.parent_id.is_none())
        .filter(|n| {
            !matches!(
                n.display_state,
                DisplayState::Done | DisplayState::Cancelled | DisplayState::Archived
            )
        })
        .collect();
    open.sort_by(|a, b| {
        a.task
            .created_at
            .cmp(&b.task.created_at)
            .then(a.task.id.cmp(&b.task.id))
    });
    let mut out = String::from(
        "[system] The task list as it is now (open top-level tasks; `capi task tree` has all):",
    );
    if open.is_empty() {
        out.push_str("\n- none");
    }
    for n in open.iter().take(MAX_ROWS) {
        let kids = match n.child_count {
            0 => String::new(),
            1 => ", 1 subtask".to_owned(),
            k => format!(", {k} subtasks"),
        };
        let _ = write!(
            out,
            "\n- {} \"{}\": {}{kids}",
            short_id(&n.task.id),
            n.task.title,
            n.display_state
        );
    }
    if open.len() > MAX_ROWS {
        let _ = write!(out, "\n- and {} more", open.len() - MAX_ROWS);
    }
    let _ = write!(
        out,
        "\nOpen asks waiting for the person: {asks_for_person}. Trust this over what you remember: a task missing here was finished, archived or deleted."
    );
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(
        id: &str,
        title: &str,
        parent: Option<&str>,
        state: DisplayState,
        kids: i64,
    ) -> TaskNode {
        let mut n: TaskNode = serde_json::from_value(serde_json::json!({
            "id": id, "parentId": parent, "title": title, "phase": "approved", "intent": "todo", "ord": 1, "brief": "", "acceptance": "",
            "createdAt": "2026-12-21T00:00:00Z", "updatedAt": "2026-12-21T00:00:00Z",
            "version": 1, "displayState": "todo", "ready": false, "onCriticalPath": false,
            "childCount": 0, "badges": {"total": 0, "done": 0, "running": 0, "failed": 0,
            "asksForUser": 0, "costUsd": 0, "costIsEstimate": false, "ownCostUsd": 0},
        }))
        .unwrap();
        n.display_state = state;
        n.child_count = kids;
        n
    }

    #[test]
    fn only_open_top_level_tasks_are_listed() {
        let nodes: HashMap<String, TaskNode> = [
            node("t_aaaa1111", "KV cache", None, DisplayState::Draft, 8),
            node(
                "t_bbbb2222",
                "Ring",
                Some("t_aaaa1111"),
                DisplayState::Draft,
                0,
            ),
            node("t_cccc3333", "Shipped", None, DisplayState::Done, 0),
            node("t_dddd4444", "Old", None, DisplayState::Archived, 0),
        ]
        .into_iter()
        .map(|n| (n.task.id.clone(), n))
        .collect();
        let d = task_digest(&nodes, 2);
        assert!(
            d.contains("- t_aaaa1111 \"KV cache\": draft, 8 subtasks"),
            "{d}"
        );
        for gone in ["Ring", "Shipped", "Old"] {
            assert!(!d.contains(gone), "{d}");
        }
        assert!(d.contains("Open asks waiting for the person: 2."));
        assert!(task_digest(&HashMap::new(), 0).contains("\n- none\n"));
    }
}
