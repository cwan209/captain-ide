//! The workspace tab's compact tree list: one row per task, in tree order, with the app-wide
//! status shape (`views::status`, shared with the sidebar, home and tree diagram) instead of the
//! TUI's emoji.

use std::collections::HashSet;
use std::hash::BuildHasher;

use super::menu::is_live;
use crate::store::model::{Data, Node, usd};
use crate::t;
use crate::views::status::Status;

/// One line of the tree list.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub id: String,
    pub title: String,
    pub depth: usize,
    pub status: Status,
    /// Has children; `folded` hides them.
    pub parent: bool,
    pub folded: bool,
    /// How many tasks it waits on (the ⇠ mark).
    pub waits: usize,
    /// `2/5` of the subtree done, for a parent.
    pub progress: Option<(u32, u32)>,
    pub cost: Option<String>,
}

/// The tree under `root` (itself first), depth first in the daemon's order, skipping archived
/// tasks and whatever sits under a folded one.
#[must_use]
pub fn rows<S: BuildHasher>(d: &Data, root: &str, folded: &HashSet<String, S>) -> Vec<Row> {
    let mut out = Vec::new();
    let mut stack: Vec<(usize, &Node)> = d.node(root).map(|r| (0, r)).into_iter().collect();
    while let Some((depth, n)) = stack.pop() {
        if n.archived_at.is_some() && n.id != root {
            continue;
        }
        let kids: Vec<&Node> = d.children(&n.id).collect();
        let fold = !kids.is_empty() && folded.contains(&n.id);
        out.push(Row {
            id: n.id.clone(),
            title: n.title.clone(),
            depth,
            status: Status::of(d, n),
            parent: !kids.is_empty(),
            folded: fold,
            waits: d.deps.iter().filter(|x| x.blocked_id == n.id).count(),
            progress: (n.badges.total > 0).then_some((n.badges.done, n.badges.total)),
            cost: (n.badges.cost_usd > 0.0)
                .then(|| usd(n.badges.cost_usd, n.badges.cost_is_estimate)),
        });
        if !fold {
            stack.extend(kids.into_iter().rev().map(|k| (depth + 1, k)));
        }
    }
    out
}

/// The row `delta` steps from `sel` (arrow keys), clamped to the list.
#[must_use]
pub fn step(rows: &[Row], sel: &str, delta: isize) -> Option<String> {
    let cur = rows.iter().position(|r| r.id == sel).unwrap_or(0);
    let next = cur
        .saturating_add_signed(delta)
        .min(rows.len().saturating_sub(1));
    rows.get(next).map(|r| r.id.clone())
}

/// The terminal's title bar: `任务名 · sonnet · 在跑 · ctx 42% · $0.25`. The run is the one the
/// terminal shows (the live one, else the one that did the work).
#[must_use]
pub fn terminal_title(d: &Data, n: &Node) -> String {
    let mut parts = vec![n.title.clone()];
    match d.run_of(n) {
        Some(r) => {
            parts.push(r.model.clone());
            parts.push(if is_live(r) {
                Status::of(d, n).label().to_owned()
            } else {
                t!("已结束", "ended").to_owned()
            });
            // Taken over: the header says so, not only the detail's small text (#604).
            if r.taken_over && is_live(r) {
                parts.push(t!("你已接管", "you took over").to_owned());
            }
            if let Some(c) = r.ctx_pct {
                parts.push(format!("ctx {c:.0}%"));
            }
        }
        None => parts.push(t!("还没有运行", "not run yet").to_owned()),
    }
    if n.badges.own_cost_usd > 0.0 {
        parts.push(usd(n.badges.own_cost_usd, n.badges.cost_is_estimate));
    }
    parts.join(" · ")
}

#[cfg(test)]
mod tests;
