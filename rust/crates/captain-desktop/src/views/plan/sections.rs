//! A plan of several parts, one part at a time (Luke picked this design 12/24): the introduction,
//! then every top-level task with its tasks and its decisions. A plan of one level has no sections
//! and stays one page.

use super::data::{PlanData, PlanNode};
use super::parts::Parts;
use super::table::rows::children;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Section {
    /// The introduction, the picture of all tasks, the decisions about the whole plan, the risks.
    #[default]
    Overview,
    /// One top-level task, by its id. Also one without tasks of its own: beside parts in colour a
    /// grey "other tasks" had numbers, but no place in the order (run with real Claude 12/24).
    Part(String),
}

/// The top-level tasks, in order: their place is their number and gives their colour. Empty where
/// they are ways to split the work, which are read side by side.
#[must_use]
pub fn parts(d: &PlanData) -> Vec<&PlanNode> {
    let top = children(d, &d.root_id);
    if top.iter().any(|n| n.is_option) {
        return Vec::new();
    }
    top
}

/// What the person can go to, in order. Empty for a plan of one level.
#[must_use]
pub fn sections(d: &PlanData) -> Vec<Section> {
    let parts = parts(d);
    if parts.iter().all(|n| children(d, &n.id).is_empty()) {
        return Vec::new();
    }
    std::iter::once(Section::Overview)
        .chain(parts.iter().map(|n| Section::Part(n.id.clone())))
        .collect()
}

/// Which section shows a task; the root is on the overview.
#[must_use]
pub fn of_task(d: &PlanData, id: &str) -> Section {
    let mut at = id.to_owned();
    // Bad data with a cycle must not hang a render.
    for _ in 0..32 {
        match d.node(&at).and_then(|n| n.parent_id.as_ref()) {
            Some(p) if *p == d.root_id => return Section::Part(at),
            Some(p) => at.clone_from(p),
            None => return Section::Overview,
        }
    }
    Section::Overview
}

/// The colour of a task: the place of its part, counted from 0, as `:::part1` in a drawing counts
/// from 1. A single part needs none.
#[must_use]
pub fn part_of(d: &PlanData, id: &str) -> Option<u8> {
    let Section::Part(part) = of_task(d, id) else {
        return None;
    };
    let parts = parts(d);
    let at = parts.iter().position(|n| n.id == part)?;
    u8::try_from(at).ok().filter(|_| parts.len() > 1)
}

/// Which section shows a decision: that of the task it names, looked for only in this plan. The
/// author may have written the start of the id.
#[must_use]
pub fn of_decision(d: &PlanData, p: &Parts, i: usize) -> Section {
    let named = p.decisions.get(i).and_then(|x| x.task.as_deref());
    let Some(named) = named.filter(|t| t.len() > 2) else {
        return Section::Overview;
    };
    if d.node(named).is_some() {
        return of_task(d, named);
    }
    let mut found = d.live().filter(|n| n.id.starts_with(named));
    match (found.next(), found.next()) {
        (Some(n), None) => of_task(d, &n.id),
        _ => Section::Overview,
    }
}

#[cfg(test)]
#[path = "sections_tests.rs"]
mod tests;
