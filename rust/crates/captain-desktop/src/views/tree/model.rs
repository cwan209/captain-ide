//! What the tree diagram draws, from `task.tree` (already checked against the snapshot by the
//! store) plus who is waiting on the person and which agents are idle or verifying.
//!
//! The rules match the TUI's `icon_of` (an ask wins, then plan options, then an idle leaf), but
//! with shapes instead of emoji: on the desktop only "needs you" may be red and only "done" green.

use std::collections::{HashMap, HashSet};

use serde::Deserialize;
use serde_json::Value;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Badges {
    pub done: u32,
    pub total: u32,
    pub cost_usd: f64,
    pub cost_is_estimate: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Verdict {
    pub stage: String,
    pub result: String,
    pub passed: Option<u32>,
    pub total: Option<u32>,
}

/// A `task.tree` node: only the fields the diagram and the archive page read.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Node {
    pub id: String,
    pub title: String,
    pub parent_id: Option<String>,
    pub display_state: String,
    pub child_count: u32,
    pub badges: Badges,
    pub archived_at: Option<String>,
    pub is_option: bool,
    pub model: Option<String>,
    pub verdict: Option<Verdict>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Dep {
    pub blocker_id: String,
    pub blocked_id: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(default)]
pub struct TreeData {
    pub nodes: Vec<Node>,
    pub deps: Vec<Dep>,
}

impl TreeData {
    /// Parses a `task.tree` result. Lenient on missing fields: a newer daemon may add some.
    pub fn from_result(v: &Value) -> Result<Self, String> {
        Self::deserialize(v).map_err(|e| format!("task.tree: {e}"))
    }
}

/// Facts from outside `task.tree` that change a node's state: open asks and live runs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Live {
    /// Tasks with an ask waiting on the person.
    pub asks: HashSet<String>,
    /// Running leaves whose agent sits at its prompt.
    pub idle: HashSet<String>,
    /// Tasks a verifier (or plan check) is reading right now.
    pub verifying: HashSet<String>,
}

/// Colour family. Luke's rule: red only for "needs you", green only for success.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    NeedsYou,
    Success,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Status {
    NeedsYou,
    Running,
    Idle,
    Verifying,
    Failed,
    Blocked,
    Draft,
    Todo,
    Done,
    Cancelled,
    Option,
    Archived,
}

impl Status {
    #[must_use]
    pub fn of(n: &Node, live: &Live) -> Self {
        if live.asks.contains(&n.id) {
            return Self::NeedsYou;
        }
        if n.is_option && n.archived_at.is_none() {
            return Self::Option;
        }
        if live.verifying.contains(&n.id) {
            return Self::Verifying;
        }
        match n.display_state.as_str() {
            // A parent's leader idles while its children work, so only a leaf counts as idle.
            "running" if n.child_count == 0 && live.idle.contains(&n.id) => Self::Idle,
            "running" => Self::Running,
            "draft" => Self::Draft,
            "failed" => Self::Failed,
            "blocked" => Self::Blocked,
            "verify" => Self::Verifying,
            "done" => Self::Done,
            "cancelled" => Self::Cancelled,
            "archived" => Self::Archived,
            _ => Self::Todo,
        }
    }

    #[must_use]
    pub fn tone(self) -> Tone {
        match self {
            Self::NeedsYou => Tone::NeedsYou,
            Self::Done => Tone::Success,
            _ => Tone::Neutral,
        }
    }

    /// The shape that tells states apart without colour.
    #[must_use]
    pub fn shape(self) -> &'static str {
        match self {
            Self::NeedsYou => "!",
            Self::Running => "●",
            Self::Idle => "◐",
            Self::Verifying => "◎",
            Self::Failed => "✕",
            Self::Blocked => "◷",
            Self::Draft => "◌",
            Self::Todo => "○",
            Self::Done => "✓",
            Self::Cancelled => "⊘",
            Self::Option => "◇",
            Self::Archived => "▣",
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::NeedsYou => "等你处理",
            Self::Running => "进行中",
            Self::Idle => "等输入",
            Self::Verifying => "验收中",
            Self::Failed => "失败",
            Self::Blocked => "等待中",
            Self::Draft => "草稿",
            Self::Todo => "待办",
            Self::Done => "完成",
            Self::Cancelled => "已取消",
            Self::Option => "备选方案",
            Self::Archived => "已归档",
        }
    }
}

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
    data: &TreeData,
    root: Option<&str>,
    folded: &HashSet<String, S>,
    live: &Live,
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
            status: Status::of(n, live),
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
pub fn deps(data: &TreeData, items: &[Item]) -> Vec<(usize, usize)> {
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

/// Dollars as the TUI shows them: `~` marks an estimate; small amounts keep a third decimal.
#[must_use]
pub fn usd(amount: f64, estimate: bool) -> String {
    let s = if amount >= 100.0 {
        format!("{amount:.0}")
    } else if amount >= 0.1 {
        format!("{amount:.2}")
    } else {
        format!("{amount:.3}")
    };
    format!("{}${s}", if estimate { "~" } else { "" })
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
