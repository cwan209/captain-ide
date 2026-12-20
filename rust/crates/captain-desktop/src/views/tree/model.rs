//! What the tree diagram draws, from the store's cached [`Data`]: depth-first items under a root,
//! with status, progress, folding and the dependencies between shown items.

use std::collections::{HashMap, HashSet};

use crate::store::model::{Data, Node, usd};
use crate::views::status::Status;

/// One box of the diagram (or one row of the `V` list), in depth-first order.
#[derive(Debug, Clone, PartialEq)]
pub struct Item {
    pub id: String,
    pub title: String,
    /// Index of the parent item in the same list; parents always come first.
    pub parent: Option<usize>,
    pub depth: usize,
    pub status: Status,
    /// Done and total children, for a parent's progress bar.
    pub progress: Option<(u32, u32)>,
    /// Children left out because the node is folded.
    pub folded: u32,
    /// Verdict, model and cost, joined by ` · `; empty when there is nothing to say.
    pub meta: String,
}

/// The visible items under `root` (every root when None), skipping archived nodes and the children
/// of `folded` ones.
#[must_use]
pub fn items<S: std::hash::BuildHasher>(
    data: &Data,
    root: Option<&str>,
    folded: &HashSet<String, S>,
) -> Vec<Item> {
    let mut kids: HashMap<&str, Vec<&Node>> = HashMap::new();
    let ids: HashSet<&str> = data.nodes.iter().map(|n| n.id.as_str()).collect();
    let mut roots = Vec::new();
    for n in data.nodes.iter().filter(|n| n.archived_at.is_none()) {
        match n.parent_id.as_deref().filter(|p| ids.contains(p)) {
            Some(p) => kids.entry(p).or_default().push(n),
            None => roots.push(n),
        }
    }
    if let Some(r) = root {
        roots = data.nodes.iter().filter(|n| n.id == r).collect();
    }
    let mut out: Vec<Item> = Vec::new();
    let mut placed: HashSet<&str> = HashSet::new();
    // (node, parent index, depth); reversed so the first root pops first.
    let mut stack: Vec<(&Node, Option<usize>, usize)> =
        roots.into_iter().rev().map(|n| (n, None, 0)).collect();
    while let Some((n, parent, depth)) = stack.pop() {
        // A parent loop in bad data would repeat forever: a node is placed once.
        if !placed.insert(n.id.as_str()) {
            continue;
        }
        let fold = folded.contains(&n.id);
        let here = out.len();
        out.push(Item {
            id: n.id.clone(),
            title: n.title.clone(),
            parent,
            depth,
            status: Status::of(data, n),
            progress: (n.badges.total > 0)
                .then_some((n.badges.done.min(n.badges.total), n.badges.total)),
            folded: if fold { n.child_count } else { 0 },
            meta: meta(n),
        });
        if fold {
            continue;
        }
        for k in kids.get(n.id.as_str()).into_iter().flatten().rev() {
            stack.push((k, Some(here), depth + 1));
        }
    }
    out
}

/// Dependencies between shown items, as (blocker, blocked) indices into `items`.
#[must_use]
pub fn deps(data: &Data, items: &[Item]) -> Vec<(usize, usize)> {
    let at: HashMap<&str, usize> = items
        .iter()
        .enumerate()
        .map(|(i, x)| (x.id.as_str(), i))
        .collect();
    data.deps
        .iter()
        .filter_map(|d| {
            Some((
                *at.get(d.blocker_id.as_str())?,
                *at.get(d.blocked_id.as_str())?,
            ))
        })
        .filter(|(a, b)| a != b)
        .collect()
}

fn meta(n: &Node) -> String {
    let mut parts = Vec::new();
    if let Some(v) = &n.verdict {
        let score = match (v.passed, v.total) {
            (Some(p), Some(t)) => format!(" {p}/{t}"),
            _ => String::new(),
        };
        parts.push(format!("{}{score}", v.result.to_uppercase()));
    }
    parts.extend(n.model.clone().filter(|m| !m.is_empty()));
    if n.badges.cost_usd > 0.0 {
        parts.push(usd(n.badges.cost_usd, n.badges.cost_is_estimate));
    }
    parts.join(" · ")
}

#[cfg(test)]
#[path = "model_tests.rs"]
pub(crate) mod tests;
