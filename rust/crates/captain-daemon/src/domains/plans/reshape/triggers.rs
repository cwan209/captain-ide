//! Which committed events can make a running tree worth a second look, and when the next look may
//! run. Pure: the domain reads the store around them.

use std::collections::HashMap;

use captain_core::{TaskIntent, TaskNode, TaskPhase};
use serde_json::Value;

use super::super::{is_live_node, top_of};
use crate::domains::git::integration::CONFLICT_NOTE;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hint {
    /// A task became done.
    Done(String),
    /// A task's branch conflicted with its parent's.
    Conflict(String),
    /// A check of the task failed (one more `verify_fail` ask).
    CheckFailed(String),
    /// Something changed on a run (its cost, its end): the run id.
    Run(String),
}

fn text<'a>(v: &'a Value, path: &[&str]) -> Option<&'a str> {
    path.iter().try_fold(v, |v, k| v.get(k))?.as_str()
}

#[must_use]
pub fn hint(e: &Value) -> Option<Hint> {
    let id = text(e, &["entityId"])?.to_owned();
    match text(e, &["type"])? {
        "task.updated" => {
            let after = text(e, &["payload", "after", "intent"])?;
            let before = text(e, &["payload", "before", "intent"]);
            (after == "done" && before != Some("done")).then_some(Hint::Done(id))
        }
        "task.logged" => text(e, &["payload", "text"])?
            .starts_with(CONFLICT_NOTE)
            .then_some(Hint::Conflict(id)),
        "ask.created" => {
            let ask = e.get("payload")?.get("ask")?;
            (text(ask, &["kind"])? == "verify_fail")
                .then(|| text(ask, &["taskId"]).map(|t| Hint::CheckFailed(t.to_owned())))?
        }
        "run.updated" | "run.ended" => Some(Hint::Run(id)),
        _ => None,
    }
}

/// The top-level task whose running tree `task_id` is in, when that tree still has a subtask that
/// has not started (other than `task_id`): only those can change. `None` for a top-level task
/// itself, a draft, or a finished tree.
#[must_use]
#[allow(clippy::implicit_hasher)] // top_of takes the default hasher
pub fn open_root(nodes: &HashMap<String, TaskNode>, task_id: &str) -> Option<String> {
    let n = nodes.get(task_id)?;
    let root_id = top_of(nodes, n)?;
    let root = nodes.get(&root_id)?;
    if root_id == task_id
        || root.task.phase != TaskPhase::Approved
        || !is_live_node(root)
        || matches!(root.task.intent, TaskIntent::Done | TaskIntent::Cancelled)
    {
        return None;
    }
    nodes
        .values()
        .any(|m| {
            m.task.id != root_id
                && m.task.id != task_id
                && is_live_node(m)
                && matches!(m.task.intent, TaskIntent::Todo | TaskIntent::Blocked)
                && m.current_run_id.is_none()
                && top_of(nodes, m).as_deref() == Some(root_id.as_str())
        })
        .then_some(root_id)
}

/// When the next check of a tree may start: at least `gap_ms` after the last, and at most
/// `per_hour` in any hour. `recent` holds start times, oldest first.
#[must_use]
pub fn next_slot(recent: &[i64], now: i64, gap_ms: i64, per_hour: usize) -> i64 {
    const HOUR: i64 = 3_600_000;
    let gap_at = recent.last().map_or(now, |t| t + gap_ms);
    let in_hour: Vec<i64> = recent.iter().copied().filter(|t| *t > now - HOUR).collect();
    let cap_at = if per_hour > 0 && in_hour.len() >= per_hour {
        in_hour[in_hour.len() - per_hour] + HOUR
    } else {
        now
    };
    gap_at.max(cap_at).max(now)
}
