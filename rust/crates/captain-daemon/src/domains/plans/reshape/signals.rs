//! What has happened on each node of a running tree, in numbers a reshape checker can weigh:
//! worker cost against a budget from the node's size, worker time, the last diff, failed checks,
//! merge conflicts.

use std::collections::HashMap;

use captain_core::domains::runs::RunListParams;
use captain_core::domains::tasks::HistoryParams;
use captain_core::{AskKind, AskListParams, Core, RunRole, Size, TaskNode};
use captain_protocol::CaptainError;

use crate::clock::ms_from_iso;
use crate::domains::git::integration::CONFLICT_NOTE;

/// A worker over this many times its budget is a reason to look again.
pub const OVER: f64 = 2.0;

/// Dollars of worker runs a task of this size is expected to take. A first guess (Luke 12/21 shadow
/// trial measures real trees); unsized tasks count as M, as the critical path does.
#[must_use]
pub fn budget_usd(size: Option<Size>) -> f64 {
    match size {
        Some(Size::S) => 1.5,
        Some(Size::L) => 10.0,
        _ => 4.0,
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NodeFacts {
    pub worker_usd: f64,
    pub worker_ms: i64,
    pub worker_runs: usize,
    pub last_diff: Option<String>,
    pub verify_fails: usize,
    pub conflicts: usize,
}

/// Failed checks (`verify_fail` asks, answered or not) on a task.
pub fn verify_fails(c: &Core, task_id: &str) -> Result<usize, CaptainError> {
    Ok(c.ask_list(&AskListParams {
        task_id: Some(task_id.to_owned()),
        limit: Some(200),
        ..AskListParams::default()
    })?
    .items
    .iter()
    .filter(|a| a.kind == AskKind::VerifyFail)
    .count())
}

/// The task's worker runs, newest first, summed.
pub fn facts(c: &Core, n: &TaskNode, now_ms: i64) -> Result<NodeFacts, CaptainError> {
    let runs = c.run_list(&RunListParams {
        task_id: Some(n.task.id.clone()),
        limit: Some(50),
        ..RunListParams::default()
    })?;
    let workers: Vec<_> = runs
        .items
        .iter()
        .filter(|r| r.role == RunRole::Worker && r.trial_id.is_none())
        .collect();
    let worker_ms = workers
        .iter()
        .filter_map(|r| {
            let from = ms_from_iso(r.started_at.as_deref()?)?;
            let to = r
                .ended_at
                .as_deref()
                .and_then(ms_from_iso)
                .unwrap_or(now_ms);
            Some((to - from).max(0))
        })
        .sum();
    let mark = format!("note: {CONFLICT_NOTE}");
    let conflicts = c
        .task_history(&HistoryParams {
            id: n.task.id.clone(),
            limit: Some(500),
            cursor: None,
        })?
        .items
        .iter()
        .filter(|i| i.kind == "task.logged" && i.text.starts_with(&mark))
        .count();
    Ok(NodeFacts {
        worker_usd: workers
            .iter()
            .filter_map(|r| r.cost_usd)
            .fold(0.0, |a, b| a + b),
        worker_ms,
        worker_runs: workers.len(),
        last_diff: workers.first().and_then(|r| r.diff_stat.clone()),
        verify_fails: verify_fails(c, &n.task.id)?,
        conflicts,
    })
}

/// One line per node, as the checker's brief shows it.
#[must_use]
pub fn line(n: &TaskNode, f: &NodeFacts) -> String {
    let size = n.task.size.map_or("unsized", |s| s.as_str());
    let mut parts = vec![
        format!("state {}", n.display_state.as_str()),
        format!(
            "worker cost ${:.2} of a ~${:.2} budget ({size})",
            f.worker_usd,
            budget_usd(n.task.size)
        ),
        format!(
            "worker time {} min over {} run(s)",
            f.worker_ms / 60_000,
            f.worker_runs
        ),
    ];
    if let Some(d) = &f.last_diff {
        parts.push(format!("last diff {d}"));
    }
    parts.push(format!("failed checks {}", f.verify_fails));
    parts.push(format!("merge conflicts {}", f.conflicts));
    parts.join(" · ")
}

/// Lines for every node given.
pub fn lines(
    c: &Core,
    nodes: &[TaskNode],
    now_ms: i64,
) -> Result<HashMap<String, String>, CaptainError> {
    nodes
        .iter()
        .map(|n| Ok((n.task.id.clone(), line(n, &facts(c, n, now_ms)?))))
        .collect()
}
