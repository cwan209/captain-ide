//! A plan of several parts, one part at a time (Luke picked this design 12/24): the introduction,
//! each part with its tasks and its decisions, and what belongs to no part. A plan without parts
//! has no sections and stays one page.

use super::data::{PlanData, PlanNode};
use super::parts::Parts;
use super::table::rows::children;

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Section {
    /// The introduction, the picture of all tasks, the decisions about the whole plan, the risks.
    #[default]
    Overview,
    /// One part, by its task id.
    Part(String),
    /// The top-level tasks that are in no part.
    Rest,
}

/// The parts of the plan with their place among the top-level tasks, which gives their number.
#[must_use]
pub fn parts(d: &PlanData) -> Vec<(usize, &PlanNode)> {
    let top = children(d, &d.root_id).into_iter().enumerate();
    top.filter(|(_, n)| !children(d, &n.id).is_empty())
        .collect()
}

/// What the person can go to, in order. Empty for a plan without parts, and for one that offers
/// ways to split the work, which are read side by side.
#[must_use]
pub fn sections(d: &PlanData) -> Vec<Section> {
    let top = children(d, &d.root_id);
    let parts = parts(d);
    if parts.is_empty() || top.iter().any(|n| n.is_option) {
        return Vec::new();
    }
    let rest = (parts.len() < top.len()).then_some(Section::Rest);
    std::iter::once(Section::Overview)
        .chain(parts.iter().map(|(_, n)| Section::Part(n.id.clone())))
        .chain(rest)
        .collect()
}

/// Which section shows a task; the root is on the overview.
#[must_use]
pub fn of_task(d: &PlanData, id: &str) -> Section {
    let mut at = id.to_owned();
    // Bad data with a cycle must not hang a render.
    for _ in 0..32 {
        let Some(n) = d.node(&at) else {
            return Section::Overview;
        };
        match &n.parent_id {
            Some(p) if *p == d.root_id => {
                return if children(d, &at).is_empty() {
                    Section::Rest
                } else {
                    Section::Part(at)
                };
            }
            Some(p) => at.clone_from(p),
            None => return Section::Overview,
        }
    }
    Section::Overview
}

/// Which part a task belongs to, counted from 0: that gives its colour.
#[must_use]
pub fn part_of(d: &PlanData, id: &str) -> Option<u8> {
    let Section::Part(part) = of_task(d, id) else {
        return None;
    };
    let at = parts(d).iter().position(|(_, n)| n.id == part)?;
    u8::try_from(at).ok().filter(|_| !sections(d).is_empty())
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
