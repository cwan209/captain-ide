//! A short list of the open top-level tasks and the person's open asks, put in front of the
//! person's message when it changed since Captain last saw it. News is pushed per event and a
//! missed kind is lost silently (a deleted tree stayed live work in Captain's head, 12/21); this
//! is what Captain checks its memory against. It also says what each tree is for and names the ones
//! finished lately: with titles of open work alone Captain opened a new tree for work that
//! continued one it had (Luke 12/23).

use std::collections::HashMap;
use std::fmt::Write as _;

use captain_core::{DisplayState, TaskNode};

use crate::clock::ms_from_iso;
use crate::run_control::short_id;

/// Beyond this many open top-level tasks the rest is a count: the list costs tokens every time it
/// changes, and `capi task tree` has the whole of it.
const MAX_ROWS: usize = 15;
/// Finished trees named, the newest first, and for how long after they finished.
const MAX_FINISHED: usize = 6;
const FINISHED_MS: i64 = 14 * 24 * 60 * 60_000;
/// Characters of a brief that say what a tree is for.
const GOAL_CHARS: usize = 100;

/// The first line of a brief, shortened. `None` when there is nothing in it.
#[must_use]
pub fn goal_line(brief: &str) -> Option<String> {
    let line = brief
        .lines()
        .map(|l| l.trim().trim_start_matches(['#', '-', '*', ' ']))
        .find(|l| !l.is_empty())?;
    let mut out: String = line.chars().take(GOAL_CHARS).collect();
    if line.chars().count() > GOAL_CHARS {
        out.push('…');
    }
    Some(out)
}

/// Done and not archived, and so lately that a follow-up still belongs to it.
#[must_use]
pub fn recently_finished(n: &TaskNode, now_ms: i64) -> bool {
    n.display_state == DisplayState::Done
        && ms_from_iso(&n.task.updated_at).is_some_and(|at| now_ms - at < FINISHED_MS)
}

/// ` [repo]` and what the tree is for.
fn about(n: &TaskNode) -> String {
    let place = match &n.task.repo {
        Some(r) => format!(" [{r}]"),
        None if n.task.no_repo => " [no repository]".to_owned(),
        None => String::new(),
    };
    let goal = goal_line(&n.task.brief).map_or_else(String::new, |g| format!(": {g}"));
    format!("{place}{goal}")
}

#[must_use]
#[allow(clippy::implicit_hasher)]
pub fn task_digest(
    nodes: &HashMap<String, TaskNode>,
    asks_for_person: usize,
    now_ms: i64,
) -> String {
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
            "\n- {} \"{}\": {}{kids}{}",
            short_id(&n.task.id),
            n.task.title,
            n.display_state,
            about(n)
        );
    }
    if open.len() > MAX_ROWS {
        let _ = write!(out, "\n- and {} more", open.len() - MAX_ROWS);
    }
    let mut finished: Vec<&TaskNode> = nodes
        .values()
        .filter(|n| n.task.parent_id.is_none() && recently_finished(n, now_ms))
        .collect();
    finished.sort_by(|a, b| {
        b.task
            .updated_at
            .cmp(&a.task.updated_at)
            .then(a.task.id.cmp(&b.task.id))
    });
    if !finished.is_empty() {
        out.push_str("\nFinished lately, still open to follow-ups:");
    }
    for n in finished.iter().take(MAX_FINISHED) {
        let _ = write!(
            out,
            "\n- {} \"{}\"{}",
            short_id(&n.task.id),
            n.task.title,
            about(n)
        );
    }
    let _ = write!(
        out,
        "\nOpen asks waiting for the person: {asks_for_person}. Trust this over what you remember: a task missing here was finished, archived or deleted. New work that continues one of these trees goes into that tree, not into a new one."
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
    fn open_and_lately_finished_trees_are_listed_with_their_goal() {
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
            node("t_eeee5555", "Long ago", None, DisplayState::Done, 0),
            node("t_dddd4444", "Old", None, DisplayState::Archived, 0),
        ]
        .into_iter()
        .map(|mut n| {
            if n.task.title == "KV cache" {
                n.task.repo = Some("kv".into());
                n.task.brief = "\n## Cache reads in memory\nMore.".into();
            }
            if n.task.title == "Long ago" {
                n.task.updated_at = "2026-11-01T00:00:00Z".into();
            }
            (n.task.id.clone(), n)
        })
        .collect();
        let now = ms_from_iso("2026-12-22T00:00:00Z").unwrap();
        let d = task_digest(&nodes, 2, now);
        assert!(
            d.contains(
                "- t_aaaa1111 \"KV cache\": draft, 8 subtasks [kv]: Cache reads in memory\n"
            ),
            "{d}"
        );
        assert!(
            d.contains("Finished lately, still open to follow-ups:\n- t_cccc3333 \"Shipped\"\n"),
            "{d}"
        );
        for gone in ["Ring", "Long ago", "Old"] {
            assert!(!d.contains(gone), "{d}");
        }
        assert!(d.contains("Open asks waiting for the person: 2."));
        assert!(task_digest(&HashMap::new(), 0, now).contains("\n- none\n"));
    }

    #[test]
    fn a_goal_is_one_short_line() {
        assert_eq!(goal_line(" \n"), None);
        assert_eq!(goal_line("- Fix it\nthen"), Some("Fix it".into()));
        let long = goal_line(&"字".repeat(200)).unwrap();
        assert_eq!(long.chars().count(), GOAL_CHARS + 1);
    }
}
