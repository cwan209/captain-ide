//! A subtask that goes far beyond its estimate: the plan was wrong about it, and what is left of it
//! may run beside it instead of after it (Luke 12/26). Only its leader can tell, and it hears of
//! nothing while a worker works.

use captain_core::{Core, RunRole, RunState, TaskIntent, TaskNode, TaskPhase};
use captain_protocol::CaptainError;

use super::super::took::{Took, took};
use super::Leaders;
use super::waking::News;
use crate::run_control::short_id;

/// Beyond an estimate this many times: the next size up is about right by then.
const FAR: i64 = 2;
/// Core refuses its leader another split after these (`tasks/commands/reshape.rs`).
const SPLITS: usize = 2;

/// Something of it may be split off: a subtask with several criteria that is no PR of its own.
fn divisible(n: &TaskNode, parent: &TaskNode) -> bool {
    let t = &n.task;
    t.size.is_some()
        && t.phase == TaskPhase::Approved
        && t.intent == TaskIntent::Todo
        && t.archived_at.is_none()
        && n.child_count == 0
        && t.reshaped.iter().filter(|r| r.under_way).count() < SPLITS
        && parent.task.pr_per_subtask != Some(true)
        && t.acceptance
            .lines()
            .filter(|l| !l.trim().is_empty())
            .count()
            > 1
}

fn far_over(c: &Core, now: i64) -> Result<Vec<(String, TaskNode, Took)>, CaptainError> {
    let nodes = c.task_nodes()?;
    let mut out = Vec::new();
    for n in nodes.values() {
        let (Some(parent), Some(run)) = (
            n.task.parent_id.as_ref().and_then(|p| nodes.get(p)),
            &n.current_run_id,
        ) else {
            continue;
        };
        if !divisible(n, parent) {
            continue;
        }
        let run = c.run_get(run)?.run;
        if run.role != RunRole::Worker || run.state != RunState::Working {
            continue;
        }
        let Some(t) = took(c, &n.task, now)?.filter(|t| t.beyond(FAR)) else {
            continue;
        };
        let mut root = parent;
        // Deeper than any real tree: bad data must not hang the daemon.
        for _ in 0..64 {
            match root.task.parent_id.as_ref().and_then(|p| nodes.get(p)) {
                Some(up) => root = up,
                None => break,
            }
        }
        out.push((root.task.id.clone(), n.clone(), t));
    }
    Ok(out)
}

impl Leaders {
    /// Tells each leader once about a subtask at work far beyond its estimate. Whether there is
    /// anything to send.
    pub(in super::super) fn tell_far_over(&self) -> Result<bool, CaptainError> {
        let now = self.rt.clock.now_ms();
        let mut any = false;
        for (root, n, t) in self.store.query(|c| far_over(c, now))? {
            if !self.lock().told_far_over.insert(n.task.id.clone()) {
                continue;
            }
            let id = short_id(&n.task.id);
            let line = format!(
                "\"{}\" ({id}) is still being worked on: {} so far. Look at what is committed on its branch. If long criteria are not begun and can be done beside the rest, split them off (`capi task split {id} …`); if not, leave it. Do not stop its worker or write to it for this.",
                n.task.title,
                t.said()
            );
            self.keep(&root, News { line, wakes: true });
            any = true;
        }
        Ok(any)
    }
}

#[cfg(test)]
#[path = "far_over_tests.rs"]
mod tests;
