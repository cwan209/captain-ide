//! When a source is looked at sooner than its interval says: a merge that a tree waited for went
//! unseen for up to 5 minutes, and "its checks still run" stood long after they had passed (real
//! Claude, 12/23).

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{Core, ItemState, Source, TaskIntent, TaskNode};
use captain_protocol::CaptainError;

use super::pr_status::pr_status_of;
use crate::clock::ms_from_iso;
use crate::domains::captain::{is_waited_for, prs_at_hand};
use crate::domains::scheduler::after_merge;
use crate::domains::subscriptions::pr_links::prs_in;

/// Quoll merged, closed or readied a PR itself. What it learned there is read at once: the title bar
/// said "3 PRs to review" for 56 s after the last one was merged (real Claude, 12/25).
#[derive(Debug, Clone, Copy)]
pub struct PrMoved;

/// GitHub allows 5000 such requests an hour; one poll is one request, however many PRs it reads.
pub(super) const QUICK_MS: f64 = 60_000.0;
/// GitHub says nothing of a new PR's checks until the first one has begun.
const NEW_PR_MS: i64 = 5 * 60_000;

/// Whether something waits for what this source would say next about a PR Captain opened: its checks
/// run, the person waits for them, it stands in the list the chat agent gave the person, or it is done and open while its tree
/// goes on.
pub(super) fn is_awaited(
    c: &Core,
    source: &Source,
    home: &Path,
    now_ms: i64,
) -> Result<bool, CaptainError> {
    let prs = c.artifact_list(&ArtifactListParams {
        kind: Some("pr".into()),
        ..ArtifactListParams::default()
    })?;
    let seen: BTreeMap<String, ItemState> = c.source_items(&source.id)?;
    // Also the person's own PR, which Quoll did not open.
    let unmerged: Vec<&String> = (seen.iter())
        .filter(|(_, it)| pr_status_of(&it.snapshot).is_some_and(|s| s.state == "OPEN"))
        .map(|(key, _)| key)
        .collect();
    if is_waited_for(c, &unmerged, home, now_ms)? {
        return Ok(true);
    }
    if prs.is_empty() {
        return Ok(false);
    }
    let mut waited_for = after_merge::prs_waited_for(c)?;
    waited_for.extend(prs_at_hand(c, now_ms)?);
    let open = |key: &String| {
        seen.get(key)
            .and_then(|it| pr_status_of(&it.snapshot))
            .is_some_and(|s| s.state == "OPEN")
    };
    if waited_for.iter().any(open) {
        return Ok(true);
    }
    let tasks = c.task_nodes()?;
    Ok(prs.iter().filter(|a| a.created_by == "system").any(|a| {
        let new = ms_from_iso(&a.created_at).is_some_and(|at| now_ms - at < NEW_PR_MS);
        prs_in(&a.ref_)
            .iter()
            .filter_map(|(key, _)| pr_status_of(&seen.get(key)?.snapshot))
            .filter(|s| s.state == "OPEN")
            .any(|s| match s.checks.as_deref() {
                Some("PENDING" | "EXPECTED") => true,
                None if new => true,
                _ => tree_waits(&tasks, &a.task_id),
            })
    }))
}

/// A part that is done, in a tree that is not: what comes after it may wait for the merge.
fn tree_waits(tasks: &HashMap<String, TaskNode>, id: &str) -> bool {
    let over = |i: TaskIntent| matches!(i, TaskIntent::Done | TaskIntent::Cancelled);
    let Some(part) = tasks.get(id).map(|n| &n.task) else {
        return false;
    };
    let mut top = part;
    while let Some(up) = top.parent_id.as_ref().and_then(|p| tasks.get(p)) {
        top = &up.task;
    }
    over(part.intent) && !over(top.intent) && top.archived_at.is_none()
}
