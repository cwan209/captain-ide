//! The waits around a task that is taken out of the plan, and whether an edit would leave tasks
//! waiting for each other for good.

use std::collections::HashSet;

use super::super::data::{Dep, PlanData, PlanNode};
use super::super::edits::{delete, delete_question};
use super::ops::{Edit, dep};
use crate::{t, tf};

/// Waits to add when `n` goes: what waited for it waits for what it waited for. Without them,
/// taking the middle step out of 1 → 2 → 3 started 3 beside 1 (exploratory test 12/23).
fn bridges<'a>(d: &'a PlanData, n: &PlanNode) -> Vec<(&'a PlanNode, &'a PlanNode)> {
    let open = |id: &str| d.node(id).filter(|x| x.live() && x.intent != "done");
    let there = |first: &PlanNode, waiting: &PlanNode| {
        d.deps
            .iter()
            .any(|x| x.blocker_id == first.id && x.blocked_id == waiting.id)
    };
    let mut out = Vec::new();
    for before in d.deps.iter().filter(|x| x.blocked_id == n.id) {
        for after in d.deps.iter().filter(|x| x.blocker_id == n.id) {
            if let (Some(first), Some(waiting)) =
                (open(&before.blocker_id), open(&after.blocked_id))
                && !there(first, waiting)
            {
                out.push((first, waiting));
            }
        }
    }
    out
}

/// Take `n` out of the plan, its waits closed over it first.
#[must_use]
pub fn take_out(d: &PlanData, n: &PlanNode) -> Edit {
    let mut last = delete(n);
    last.call.confirmed = true;
    last.confirm = false;
    let mut e = Edit::from(last);
    let waits = bridges(d, n)
        .into_iter()
        .map(|(first, waiting)| dep("task.addDep", &first.id, &waiting.id));
    e.steps.splice(0..0, waits);
    e
}

/// What to ask first: what goes, and who waits for whom after it.
#[must_use]
pub fn take_out_question(d: &PlanData, n: &PlanNode) -> String {
    let mut ask = delete_question(d, n);
    let waits: Vec<String> = bridges(d, n)
        .into_iter()
        .map(|(first, waiting)| {
            tf!(
                "「{}」改为等「{}」做完",
                "“{}” will wait for “{}” instead",
                waiting.title,
                first.title
            )
        })
        .collect();
    if !waits.is_empty() {
        ask.push_str(&tf!("{}。", " {}.", waits.join(t!("，", ", "))));
    }
    ask
}

/// Live tasks that can never start: they sit in, or wait on, a circle of waits and subtasks (core
/// `tasks::derive::deadlocked`). A task starts after its parent starts and its blockers finish; it
/// finishes after its subtasks do.
#[must_use]
pub fn stuck(nodes: &[PlanNode], deps: &[Dep]) -> HashSet<String> {
    let live: Vec<&PlanNode> = nodes.iter().filter(|n| n.live()).collect();
    let is_live = |id: &str| live.iter().any(|n| n.id == id);
    let (mut starts, mut ends) = (HashSet::new(), HashSet::new());
    loop {
        let before = starts.len() + ends.len();
        for n in &live {
            let id = n.id.as_str();
            let above = n.parent_id.as_deref();
            let blocked = deps.iter().any(|x| {
                x.blocked_id == id
                    && is_live(&x.blocker_id)
                    && !ends.contains(x.blocker_id.as_str())
            });
            if !blocked && above.is_none_or(|p| !is_live(p) || starts.contains(p)) {
                starts.insert(id);
            }
            let open = |k: &&&PlanNode| {
                k.parent_id.as_deref() == Some(id) && !ends.contains(k.id.as_str())
            };
            if starts.contains(id) && !live.iter().any(|k| open(&k)) {
                ends.insert(id);
            }
        }
        if starts.len() + ends.len() == before {
            break;
        }
    }
    live.iter()
        .filter(|n| !starts.contains(n.id.as_str()))
        .map(|n| n.id.clone())
        .collect()
}

#[cfg(test)]
#[path = "links_tests.rs"]
mod tests;
