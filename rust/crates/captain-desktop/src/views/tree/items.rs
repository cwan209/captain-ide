//! What the tree picture shows, from the store's cached [`Data`]: the main task, its subtasks, and
//! the subtasks of every one that is opened, with the lines between them.

use std::collections::{HashMap, HashSet};

use crate::store::model::{Data, Node, usd};
use crate::views::sidebar::rollup::Rollup;
use crate::views::status::Status;

/// One card, or one frame when it is [`Item::open`].
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    /// Index of the task it is a part of; parents come first. None only for the main task.
    pub parent: Option<usize>,
    pub status: Status,
    /// Something under it waits for the person while it is shut, so the card has to say so.
    pub needs_inside: bool,
    /// Done and all subtasks.
    pub progress: Option<(u32, u32)>,
    /// How many subtasks it can open to; 0 for a task without any.
    pub kids: u32,
    /// Drawn as a frame around its subtasks.
    pub open: bool,
    /// Verdict, size, model and cost, joined by ` · `.
    pub meta: String,
}

/// The main task `root` and what is visible under it: parents before their subtasks, subtasks in
/// the plan's order. Archived ones are left out.
#[must_use]
pub fn items<S: std::hash::BuildHasher>(
    data: &Data,
    root: &str,
    opened: &HashSet<String, S>,
) -> Vec<Item> {
    let kids = kids(data);
    let waiting = waiting(data);
    let rollup = Rollup::new(data);
    let mut out: Vec<Item> = Vec::new();
    let mut placed: HashSet<&str> = HashSet::new();
    let mut stack: Vec<(&Node, Option<usize>)> =
        data.node(root).into_iter().map(|n| (n, None)).collect();
    while let Some((n, parent)) = stack.pop() {
        // A parent loop in bad data would repeat forever: a task is placed once.
        if !placed.insert(n.id.as_str()) {
            continue;
        }
        let under = kids.get(n.id.as_str()).map_or(&[][..], Vec::as_slice);
        let open = parent.is_some() && !under.is_empty() && opened.contains(&n.id);
        let here = out.len();
        out.push(Item {
            id: n.id.clone(),
            title: n.title.clone(),
            parent,
            status: rollup.under_way(data, n),
            needs_inside: parent.is_some() && !open && waiting.contains(n.id.as_str()),
            progress: (n.badges.total > 0)
                .then_some((n.badges.done.min(n.badges.total), n.badges.total)),
            kids: u32::try_from(under.len()).unwrap_or(u32::MAX),
            open,
            meta: meta(n),
        });
        if parent.is_none() || open {
            stack.extend(under.iter().rev().map(|k| (*k, Some(here))));
        }
    }
    out
}

fn kids(data: &Data) -> HashMap<&str, Vec<&Node>> {
    let mut kids: HashMap<&str, Vec<&Node>> = HashMap::new();
    for n in data.nodes.iter().filter(|n| n.archived_at.is_none()) {
        if let Some(p) = n.parent_id.as_deref() {
            kids.entry(p).or_default().push(n);
        }
    }
    kids
}

/// Every task above one that waits for the person.
fn waiting(data: &Data) -> HashSet<&str> {
    let above = parents(data);
    let mut out = HashSet::new();
    for a in data.asks() {
        let mut at = a.task_id.as_deref().and_then(|t| above.get(t));
        while let Some(p) = at {
            if !out.insert(*p) {
                break;
            }
            at = above.get(p);
        }
    }
    out
}

fn parents(data: &Data) -> HashMap<&str, &str> {
    data.nodes
        .iter()
        .filter_map(|n| Some((n.id.as_str(), n.parent_id.as_deref()?)))
        .collect()
}

/// The tasks from right under the main task down to `id`, `id` left out: what has to be open for
/// `id` to show.
#[must_use]
pub fn chain(data: &Data, id: &str) -> Vec<String> {
    let above = parents(data);
    let mut out = Vec::new();
    let mut at = id;
    // A cycle in bad data must end.
    while let Some(p) = above.get(at).filter(|_| out.len() < 64) {
        out.push((*p).to_owned());
        at = p;
    }
    // The last one is the main task itself.
    out.pop();
    out.reverse();
    out
}

/// Every task under `root` that has subtasks: what 全部展开 opens.
#[must_use]
pub fn nests(data: &Data, root: &str) -> Vec<String> {
    let kids = kids(data);
    let mut out = Vec::new();
    let mut seen = HashSet::from([root]);
    let mut stack = vec![root];
    while let Some(id) = stack.pop() {
        for n in kids.get(id).into_iter().flatten() {
            if kids.contains_key(n.id.as_str()) && seen.insert(n.id.as_str()) {
                out.push(n.id.clone());
                stack.push(&n.id);
            }
        }
    }
    out
}

/// Who waits for whom among the shown items, as (first, then) indices, both parts of the same
/// task. A wait between tasks of different branches shows between the two branches, since that is
/// where the order it forces can be seen.
#[must_use]
pub fn waits(data: &Data, items: &[Item]) -> Vec<(usize, usize)> {
    let at: HashMap<&str, usize> = items
        .iter()
        .enumerate()
        .map(|(i, x)| (x.id.as_str(), i))
        .collect();
    let above = parents(data);
    let line = |id: &str| {
        let mut out = vec![id.to_owned()];
        let mut at = id;
        while let Some(p) = above.get(at).filter(|_| out.len() < 64) {
            out.push((*p).to_owned());
            at = p;
        }
        out.reverse();
        out
    };
    let mut out = Vec::new();
    for d in &data.deps {
        let (a, b) = (line(&d.blocker_id), line(&d.blocked_id));
        // The first place where the two part ways.
        let Some((x, y)) = a.iter().zip(&b).find(|(x, y)| x != y) else {
            continue;
        };
        if let (Some(&x), Some(&y)) = (at.get(x.as_str()), at.get(y.as_str()))
            && items[x].parent == items[y].parent
            && !out.contains(&(x, y))
        {
            out.push((x, y));
        }
    }
    out
}

fn meta(n: &Node) -> String {
    let mut parts = Vec::new();
    if let Some(v) = &n.verdict {
        parts.push(crate::views::score::words(&v.result, v.passed, v.total));
    }
    parts.extend(n.size.clone().filter(|m| !m.is_empty()));
    parts.extend(n.model.clone().filter(|m| !m.is_empty()));
    if n.badges.cost_usd > 0.0 {
        parts.push(usd(n.badges.cost_usd, n.badges.cost_is_estimate));
    }
    parts.join(" · ")
}

#[cfg(test)]
#[path = "items_tests.rs"]
pub(crate) mod tests;
