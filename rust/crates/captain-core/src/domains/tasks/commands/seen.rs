//! An approval counts for what the person read (protocol 1.51.0). The version of the approved task
//! says nothing about its subtasks, their order or the plan's text: rewritten while the person
//! read them, they were approved unseen (exploratory test, 12/23).

use std::collections::{BTreeSet, HashMap, HashSet};

use rusqlite::Connection;
use serde_json::json;

use super::PlanSeen;
use crate::Result;
use crate::domains::plans::find_plan;
use crate::domains::tasks::rows::all_deps;
use crate::error::{ErrorExt, conflict};
use crate::model::{Task, TaskIntent};

/// Refuses when the tree under `root` is not the one in `seen`, and says what differs.
pub(super) fn refuse_unseen(
    conn: &Connection,
    root: &Task,
    tasks: &[Task],
    in_subtree: &HashSet<String>,
    seen: &PlanSeen,
) -> Result<()> {
    let read: HashMap<&str, i64> = seen
        .tasks
        .iter()
        .map(|t| (t.id.as_str(), t.version))
        .collect();
    // The app shows no cancelled task, and so does not send it: a plan whose leader had dropped one
    // could never be approved there (real Claude, 12/26). One cancelled since it was read is sent.
    let not_shown = |t: &Task| t.intent == TaskIntent::Cancelled && !read.contains_key(&*t.id);
    let hidden: HashSet<&str> = (tasks.iter())
        .filter(|t| not_shown(t))
        .map(|t| t.id.as_str())
        .collect();
    let now: HashMap<&str, i64> = tasks
        .iter()
        .filter(|t| in_subtree.contains(&t.id) && t.archived_at.is_none())
        .filter(|t| !hidden.contains(t.id.as_str()))
        .map(|t| (t.id.as_str(), t.version))
        .collect();
    // Added, changed, or gone.
    let ids: BTreeSet<&str> = now.keys().chain(read.keys()).copied().collect();
    let other: Vec<&str> = ids
        .into_iter()
        .filter(|id| now.get(id) != read.get(id))
        .collect();

    let version = find_plan(conn, &root.id)?.map_or(0, |p| p.version);
    let plan = seen.plan_version.is_some_and(|v| v != version);

    let all = all_deps(conn)?;
    let has = |id: &String| now.contains_key(id.as_str());
    let order: HashSet<(&str, &str)> = all
        .iter()
        .filter(|d| has(&d.blocker_id) && has(&d.blocked_id))
        .map(|d| (d.blocker_id.as_str(), d.blocked_id.as_str()))
        .collect();
    let order_read: HashSet<(&str, &str)> = seen
        .deps
        .iter()
        .map(|d| (d.blocker_id.as_str(), d.blocked_id.as_str()))
        .filter(|(a, b)| !hidden.contains(a) && !hidden.contains(b))
        .collect();
    let deps = order != order_read;

    if !plan && !deps && other.is_empty() {
        return Ok(());
    }
    let mut what = Vec::new();
    if plan {
        what.push("its text".to_owned());
    }
    if !other.is_empty() {
        what.push(format!("{} task(s)", other.len()));
    }
    if deps {
        what.push("the order of its tasks".to_owned());
    }
    Err(conflict(format!(
        "nothing was approved: the plan of {} changed after it was read ({})",
        root.id,
        what.join(", ")
    ))
    .hint("read the plan again, then approve it")
    .data(json!({ "changed": { "plan": plan, "tasks": other, "deps": deps } })))
}
