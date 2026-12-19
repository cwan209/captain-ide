//! The daemon's state as the panels read it: only the fields they draw, parsed leniently from the
//! results of `task.tree`, `run.list` and `ask.trees` (already checked against the snapshot).

use std::collections::HashMap;

use serde::Deserialize;

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Badges {
    pub done: u32,
    pub total: u32,
    pub running: u32,
    pub failed: u32,
    pub asks_for_user: u32,
    /// The whole subtree's spend; `own_cost_usd` is this node's runs alone.
    pub cost_usd: f64,
    pub own_cost_usd: f64,
    pub cost_is_estimate: bool,
}

/// A node's newest verdict, as `task.tree` gives it.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Verdict {
    pub stage: String,
    pub result: String,
    pub passed: Option<u32>,
    pub total: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Dep {
    pub blocker_id: String,
    pub blocked_id: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Node {
    pub id: String,
    pub title: String,
    pub parent_id: Option<String>,
    pub display_state: String,
    pub intent: String,
    pub child_count: u32,
    pub badges: Badges,
    pub current_run_id: Option<String>,
    pub leader_run_id: Option<String>,
    pub picked_run_id: Option<String>,
    pub archived_at: Option<String>,
    pub is_option: bool,
    pub version: u64,
    pub phase: String,
    pub brief: String,
    pub acceptance: String,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub size: Option<String>,
    pub verdict: Option<Verdict>,
    pub wave: Option<u32>,
    pub on_critical_path: bool,
    pub repo: Option<String>,
    pub no_repo: bool,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Ask {
    pub id: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub kind: String,
    pub body: String,
    pub state: String,
    pub author: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct AskTree {
    pub root_id: String,
    pub title: String,
    pub asks: Vec<Ask>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Run {
    pub id: String,
    pub task_id: Option<String>,
    pub state: String,
    pub role: String,
    pub model: String,
    /// `plan_check` for a verifier that reads a split rather than finished work.
    pub purpose: Option<String>,
    pub ended_at: Option<String>,
    pub taken_over: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Data {
    /// Depth-first, as `task.tree` returns them.
    pub nodes: Vec<Node>,
    pub deps: Vec<Dep>,
    pub ask_trees: Vec<AskTree>,
    pub loose_asks: Vec<Ask>,
    pub runs: HashMap<String, Run>,
    pub connected: bool,
    pub loaded: bool,
    pub error: Option<String>,
    /// Events seen per entity kind since the panel started: views that fetch their own data
    /// (plan docs, comments, a node's detail) refetch when the count of their kind moves.
    pub bumps: HashMap<String, u64>,
}

impl Data {
    pub fn top_level(&self) -> impl Iterator<Item = &Node> {
        self.nodes
            .iter()
            .filter(|n| n.parent_id.is_none() && n.archived_at.is_none())
    }

    #[must_use]
    pub fn node(&self, id: &str) -> Option<&Node> {
        self.nodes.iter().find(|n| n.id == id)
    }

    pub fn children<'a>(&'a self, id: &'a str) -> impl Iterator<Item = &'a Node> {
        self.nodes
            .iter()
            .filter(move |n| n.parent_id.as_deref() == Some(id) && n.archived_at.is_none())
    }

    /// Every ask waiting on the person, tree by tree, then the ones outside any tree.
    pub fn asks(&self) -> impl Iterator<Item = &Ask> {
        self.ask_trees
            .iter()
            .flat_map(|t| t.asks.iter())
            .chain(self.loose_asks.iter())
    }

    /// The run whose terminal a node shows: the live one, else the one that did the work.
    #[must_use]
    pub fn run_of(&self, n: &Node) -> Option<&Run> {
        let id = n
            .current_run_id
            .as_ref()
            .or(n.leader_run_id.as_ref())
            .or(n.picked_run_id.as_ref())?;
        self.runs.get(id)
    }

    #[must_use]
    pub fn root_of<'a>(&'a self, id: &'a str) -> &'a str {
        let mut cur = id;
        while let Some(p) = self.node(cur).and_then(|n| n.parent_id.as_deref()) {
            cur = p;
        }
        cur
    }
}

/// Status emoji. Only characters that are emoji-presentation on their own: a VS16 sequence like ⏸️
/// is two cells in iTerm2 but one in some terminals, which shifts a whole row (TS TUI, 12/17).
#[must_use]
pub fn icon_of(d: &Data, n: &Node) -> &'static str {
    if d.asks().any(|a| a.task_id.as_deref() == Some(&n.id)) {
        return "🙋";
    }
    // A plan option never runs: it is a choice, marked as one.
    if n.is_option && n.archived_at.is_none() {
        return "🔀";
    }
    // A running leaf whose agent sits at its prompt waits for input; a parent's leader idles while
    // its children work, so it keeps 🔄.
    if n.display_state == "running"
        && n.child_count == 0
        && d.run_of(n).is_some_and(|r| r.state == "idle")
    {
        return "💤";
    }
    match n.display_state.as_str() {
        "draft" => "📝",
        "running" => "🔄",
        "failed" => "❌",
        "blocked" => "⏳",
        "verify" => "🔍",
        "done" => "✅",
        "cancelled" => "⛔",
        "archived" => "📦",
        _ => "⚪",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, parent: Option<&str>, state: &str) -> Node {
        Node {
            id: id.into(),
            title: id.into(),
            parent_id: parent.map(Into::into),
            display_state: state.into(),
            ..Node::default()
        }
    }

    #[test]
    fn icons_prefer_asks_then_idle_agents() {
        let mut d = Data {
            nodes: vec![
                node("t_1", None, "running"),
                node("t_2", Some("t_1"), "running"),
            ],
            ..Data::default()
        };
        d.nodes[1].current_run_id = Some("r_1".into());
        d.runs.insert(
            "r_1".into(),
            Run {
                id: "r_1".into(),
                state: "idle".into(),
                ..Run::default()
            },
        );
        assert_eq!(icon_of(&d, &d.nodes[1]), "💤");
        d.nodes[0].child_count = 1;
        assert_eq!(icon_of(&d, &d.nodes[0]), "🔄");
        d.loose_asks.push(Ask {
            task_id: Some("t_2".into()),
            ..Ask::default()
        });
        assert_eq!(icon_of(&d, &d.nodes[1]), "🙋");
        assert_eq!(d.root_of("t_2"), "t_1");
        assert_eq!(d.top_level().count(), 1);
    }

    #[test]
    fn parses_task_tree_nodes_leniently() {
        let n: Node = serde_json::from_value(serde_json::json!({
            "id": "t_1", "title": "A", "parentId": null, "displayState": "todo",
            "badges": {"done": 1, "total": 3, "costUsd": 0.5}, "somethingNew": true
        }))
        .unwrap();
        assert_eq!((n.badges.done, n.badges.total), (1, 3));
    }
}
