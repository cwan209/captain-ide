//! What the plan page reads for one tree: its nodes with plan-time fields, PLAN.md as `plan.get`
//! generates it, the comment threads, and the open plan review. Parsed leniently from results
//! already checked against the snapshot. Same rules as the TUI's `panel/task/plandata.rs`.

use std::collections::{HashMap, HashSet};

use crate::store::order::InTree;
use crate::{t, tf};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PlanNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub title: String,
    pub brief: String,
    pub acceptance: String,
    pub phase: String,
    pub intent: String,
    pub archived_at: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub size: Option<String>,
    pub is_option: bool,
    /// On the top-level task: each part opens a PR of its own, not one for all.
    pub pr_per_subtask: Option<bool>,
    /// Whether a verifier checks it by itself (1.78.0): `own`, `all` with everything under it, `key`.
    pub verify: Option<String>,
    pub wave: Option<u32>,
    pub on_critical_path: bool,
    pub child_count: u32,
    pub version: u64,
    /// RFC 3339 UTC, as the daemon writes every timestamp: compares as text.
    pub updated_at: String,
}

impl InTree for PlanNode {
    fn id(&self) -> &str {
        &self.id
    }
    fn parent(&self) -> Option<&str> {
        self.parent_id.as_deref()
    }
}

impl PlanNode {
    pub(super) fn live(&self) -> bool {
        self.archived_at.is_none() && self.intent != "cancelled"
    }
}

/// Which text of a task a section or comment is on.
#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Field {
    Title,
    Brief,
    Acceptance,
    PlanProse,
    Node,
    /// The mockup of the plan (1.75.0): see `Thread::spot`.
    Mockup,
}

impl Field {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Title => "title",
            Self::Brief => "brief",
            Self::Acceptance => "acceptance",
            Self::PlanProse => "plan_prose",
            Self::Node => "node",
            Self::Mockup => "mockup",
        }
    }
}

/// Where a field PLAN.md copies verbatim starts in it.
#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Section {
    pub task_id: String,
    pub field: Field,
    pub line: usize,
    /// UTF-16 units into `line` where the field starts (after `# ` and the like).
    #[serde(default)]
    pub col: usize,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Plan {
    pub prose: String,
    pub version: u64,
    /// The same plan part by part (1.44.0); `None` for one written as prose.
    pub parts: Option<super::parts::Parts>,
    /// How its pages will look (1.73.0).
    pub mockup: Option<super::mockup::Mockup>,
}

/// `plan.get`'s answer.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct PlanDoc {
    pub plan: Option<Plan>,
    pub markdown: String,
    pub sections: Vec<Section>,
}

impl PlanDoc {
    #[must_use]
    pub fn prose(&self) -> &str {
        self.plan.as_ref().map_or("", |p| p.prose.as_str())
    }
}

#[derive(Debug, Clone, Copy, Deserialize, PartialEq, Eq)]
pub struct Anchor {
    pub start: usize,
    pub end: usize,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct Comment {
    pub id: String,
    pub author: String,
    pub body: String,
    /// Like `ReviewAsk::created_at`.
    pub created_at: String,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Thread {
    pub id: String,
    pub task_id: String,
    pub field: Field,
    #[serde(default)]
    pub quote: String,
    #[serde(default)]
    pub anchor: Option<Anchor>,
    #[serde(default)]
    pub spot: Option<super::mockup::Spot>,
    #[serde(default)]
    pub label: Option<String>,
    pub state: String,
    #[serde(default)]
    pub comments: Vec<Comment>,
}

impl Thread {
    #[must_use]
    pub fn resolved(&self) -> bool {
        self.state == "resolved"
    }

    /// A finding of the plan check (or a reshape suggestion). The leader deals with those, and the
    /// person does not want to see them (Luke 12/24: "这些不用给我看，让leader处理"). One they wrote
    /// on is their talk now.
    #[must_use]
    pub fn for_the_leader(&self) -> bool {
        self.label.is_some()
            && self
                .comments
                .first()
                .is_some_and(|c| c.author.starts_with("run:"))
            && self.comments.iter().all(|c| c.author != "user")
    }
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct ReviewAsk {
    pub id: String,
    pub task_id: Option<String>,
    pub kind: String,
    pub author: String,
    pub body: String,
    /// RFC 3339 UTC, comparable with `PlanNode::updated_at` as text.
    pub created_at: String,
    /// What the person wrote instead of approving; "approved" when they did.
    pub answer: Option<String>,
    pub answered_at: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase", default)]
pub struct RunInfo {
    pub id: String,
    pub role: String,
    pub purpose: Option<String>,
    pub task_id: Option<String>,
    pub trial_id: Option<String>,
}

/// `blocked` starts only after `blocker` is done (`task.tree` deps).
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Dep {
    pub blocker_id: String,
    pub blocked_id: String,
}

/// One tree's plan, as the plan tab and the review card draw it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PlanData {
    pub root_id: String,
    /// Depth-first from the root, as `task.tree` returns them.
    pub nodes: Vec<PlanNode>,
    /// Dependencies between the tree's nodes.
    pub deps: Vec<Dep>,
    pub doc: Option<PlanDoc>,
    pub threads: Vec<Thread>,
    /// Open `plan_review` asks on the tree.
    pub reviews: Vec<ReviewAsk>,
    /// Every open ask as last read, kept so a refetched tree re-filters them.
    pub all_reviews: Vec<ReviewAsk>,
    /// The plan reviews the person has answered.
    pub answered: Vec<ReviewAsk>,
    pub runs: HashMap<String, RunInfo>,
    /// The daemon's model for tasks that set none (`system.status`, 1.28.0); older daemons omit it.
    pub default_model: Option<String>,
    /// The tasks being archived, by the store's marks (`PlanPage::show_archiving`).
    pub archiving: HashSet<String>,
    pub loaded: bool,
    pub error: Option<String>,
}

/// What `plan.approve` would refuse, counted the way the card says it (TS `planSummary`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Summary {
    pub drafts: usize,
    pub missing: Vec<String>,
    pub options: usize,
}

impl PlanData {
    #[must_use]
    pub fn node(&self, id: &str) -> Option<&PlanNode> {
        self.nodes.iter().find(|n| n.id == id)
    }

    #[must_use]
    pub fn root(&self) -> Option<&PlanNode> {
        self.node(&self.root_id)
    }

    /// Whether an eval ran on the task: its results go when the task is deleted.
    #[must_use]
    pub fn has_eval(&self, id: &str) -> bool {
        self.runs
            .values()
            .any(|r| r.trial_id.is_some() && r.task_id.as_deref() == Some(id))
    }

    /// The nodes that are part of the plan, in tree order: not the archived ones, nor the cancelled
    /// ones, which kept their numbers and "can start right away" (run with real Claude 12/24).
    pub fn live(&self) -> impl Iterator<Item = &PlanNode> {
        let root = &self.root_id;
        self.nodes.iter().filter(move |n| n.live() || n.id == *root)
    }

    /// Live nodes as the plan tree lists them: each parent then its children, siblings in batch
    /// order (unbatched last), the daemon's order within a batch (#308).
    #[must_use]
    pub fn ordered(&self) -> Vec<&PlanNode> {
        let live: Vec<&PlanNode> = self.live().collect();
        let has = |id: &str| live.iter().any(|n| n.id == id);
        let kids = |parent: Option<&str>| {
            let mut k: Vec<(usize, &PlanNode)> = live
                .iter()
                .enumerate()
                .filter(|(_, n)| match parent {
                    Some(p) => n.parent_id.as_deref() == Some(p),
                    None => n.parent_id.as_deref().is_none_or(|p| !has(p)),
                })
                .map(|(i, n)| (i, *n))
                .collect();
            k.sort_by_key(|(i, n)| (n.wave.unwrap_or(u32::MAX), *i));
            k.into_iter().map(|(_, n)| n).collect::<Vec<_>>()
        };
        let mut out = Vec::with_capacity(live.len());
        let mut stack: Vec<&PlanNode> = kids(None).into_iter().rev().collect();
        while let Some(n) = stack.pop() {
            out.push(n);
            stack.extend(kids(Some(n.id.as_str())).into_iter().rev());
        }
        out
    }

    /// The nearest model and effort set on `id`'s ancestors: what it runs on without its own
    /// (the daemon reads the same at run start, #604).
    #[must_use]
    pub fn inherited(&self, id: &str) -> Inherited {
        let mut out = Inherited::default();
        let mut cur = self.node(id).and_then(|n| n.parent_id.as_deref());
        // Bounded: a cycle in bad data must not hang a render.
        for _ in 0..64 {
            let Some(p) = cur.and_then(|p| self.node(p)) else {
                break;
            };
            if out.model.is_none() {
                out.model.clone_from(&p.model);
            }
            if out.effort.is_none() {
                out.effort.clone_from(&p.effort);
            }
            cur = p.parent_id.as_deref();
        }
        out
    }

    #[must_use]
    pub fn depth(&self, id: &str) -> usize {
        let mut d = 0;
        let mut cur = self.node(id).and_then(|n| n.parent_id.as_deref());
        while let Some(p) = cur {
            d += 1;
            cur = self.node(p).and_then(|n| n.parent_id.as_deref());
        }
        d
    }

    /// What the plan decides, for one handed in by parts.
    #[must_use]
    pub fn decisions(&self) -> &[super::parts::Decision] {
        let plan = self.doc.as_ref().and_then(|d| d.plan.as_ref());
        plan.and_then(|p| p.parts.as_ref())
            .map_or(&[], |p| &p.decisions)
    }

    #[must_use]
    pub fn open_threads(&self) -> usize {
        self.threads.iter().filter(|t| !t.resolved()).count()
    }

    /// Open threads that end with the person's own words: nobody took them up yet. One on a
    /// task since archived gets no answer, so it does not count.
    #[must_use]
    pub fn unanswered(&self) -> usize {
        self.threads
            .iter()
            .filter(|t| !t.resolved() && self.node(&t.task_id).is_some())
            .filter(|t| t.comments.last().is_some_and(|c| c.author == "user"))
            .count()
    }

    /// Every comment the person wrote, answered or not.
    #[must_use]
    pub fn own_comments(&self) -> usize {
        let all = self.threads.iter().flat_map(|t| &t.comments);
        all.filter(|c| c.author == "user").count()
    }

    /// When the person first wrote on the plan handed in at `since`.
    #[must_use]
    pub fn first_words_after(&self, since: &str) -> Option<&str> {
        let all = self.threads.iter().flat_map(|t| &t.comments);
        all.filter(|c| c.author == "user" && c.created_at.as_str() > since)
            .map(|c| c.created_at.as_str())
            .min()
    }

    #[must_use]
    pub fn open_on(&self, task: &str) -> usize {
        self.threads
            .iter()
            .filter(|t| !t.resolved() && t.task_id == task)
            .count()
    }

    #[must_use]
    pub fn review(&self) -> Option<&ReviewAsk> {
        self.reviews.first()
    }

    /// Unpicked split options (#108) are alternatives, not parts of the plan: counted apart.
    #[must_use]
    pub fn summary(&self) -> Summary {
        let all: Vec<&PlanNode> = self.nodes.iter().filter(|n| n.live()).collect();
        let options = all.iter().filter(|n| n.is_option).count();
        let mut in_option: HashSet<&str> = HashSet::new();
        for n in &all {
            if n.is_option
                || n.parent_id
                    .as_deref()
                    .is_some_and(|p| in_option.contains(p))
            {
                in_option.insert(&n.id);
            }
        }
        let live: Vec<&&PlanNode> = all
            .iter()
            .filter(|n| !in_option.contains(n.id.as_str()))
            .collect();
        let parents: HashSet<&str> = live.iter().filter_map(|n| n.parent_id.as_deref()).collect();
        let drafts: Vec<&&&PlanNode> = live.iter().filter(|n| n.phase == "draft").collect();
        let missing = drafts
            .iter()
            .filter(|n| !parents.contains(n.id.as_str()))
            .filter(|n| n.brief.trim().is_empty() || n.acceptance.trim().is_empty())
            .map(|n| n.title.clone())
            .collect();
        Summary {
            drafts: drafts.len(),
            missing,
            options,
        }
    }

    /// Who wrote a comment, in words: a run reads as its job (计划检查, worker, leader) (#194).
    #[must_use]
    pub fn author(&self, author: &str) -> String {
        if author == "user" {
            return t!("你", "You").into();
        }
        if author == "captain" {
            return "Quoll".into();
        }
        if let Some(run) = author.strip_prefix("run:") {
            return self.runs.get(run).map_or_else(
                || "agent".into(),
                |r| {
                    if r.purpose.as_deref() == Some("plan_check") {
                        t!("计划检查", "Plan check").into()
                    } else {
                        match r.role.as_str() {
                            // The tree's leader plans drafts and answers their comments.
                            "leader" => t!("负责人", "Leader").into(),
                            "worker" => t!("执行者", "Worker").into(),
                            other => other.to_owned(),
                        }
                    }
                },
            );
        }
        author.split(':').next().unwrap_or(author).to_owned()
    }
}

/// What a node gets from its ancestors when it sets nothing itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inherited {
    pub model: Option<String>,
    pub effort: Option<String>,
}

/// `sonnet · high · 大小 M · 批次 2 · 关键`: the plan-time facts of a node, never run state, so a
/// running tree reads the same as when it was approved (#162).
#[must_use]
pub fn plan_facts(n: &PlanNode, from_tree: &Inherited, default_model: Option<&str>) -> String {
    let mut parts: Vec<String> = Vec::new();
    // A node without its own model runs on its tree's (#604), else the default: say which, so the
    // tree never looks blank.
    parts.extend(
        n.model
            .clone()
            .or_else(|| {
                from_tree
                    .model
                    .as_ref()
                    .map(|m| tf!("{m}（继承）", "{m} (inherited)"))
            })
            .or_else(|| default_model.map(|m| tf!("{m}（默认）", "{m} (default)"))),
    );
    parts.extend(n.effort.clone().or_else(|| {
        from_tree
            .effort
            .as_ref()
            .map(|e| tf!("{e}（继承）", "{e} (inherited)"))
    }));
    if let Some(s) = &n.size {
        parts.push(tf!("大小 {s}", "size {s}"));
    }
    if let (Some(w), Some(_)) = (n.wave, &n.parent_id) {
        parts.push(tf!(
            "批次 {}{}",
            "batch {}{}",
            w + 1,
            if n.on_critical_path {
                t!(" · 关键路径", " · critical path")
            } else {
                ""
            }
        ));
    }
    parts.join(" · ")
}

#[cfg(test)]
pub(crate) mod fixtures {
    use super::*;

    #[must_use]
    pub fn node(id: &str, parent: Option<&str>, title: &str) -> PlanNode {
        PlanNode {
            id: id.into(),
            parent_id: parent.map(Into::into),
            title: title.into(),
            brief: "b".into(),
            acceptance: "a".into(),
            phase: "draft".into(),
            intent: "todo".into(),
            ..PlanNode::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::node;
    use super::*;

    #[test]
    fn summary_counts_missing_leaves_and_options() {
        let mut d = PlanData {
            root_id: "t_r".into(),
            nodes: vec![
                node("t_r", None, "root"),
                node("t_a", Some("t_r"), "A"),
                node("t_b", Some("t_r"), "B"),
            ],
            ..PlanData::default()
        };
        d.nodes[0].brief = String::new();
        d.nodes[2].acceptance = String::new();
        let s = d.summary();
        assert_eq!(s.drafts, 3);
        // The root has children: its own brief is not required.
        assert_eq!(s.missing, vec!["B".to_owned()]);
        d.nodes[1].is_option = true;
        d.nodes.push(node("t_c", Some("t_a"), "C"));
        d.nodes[3].brief = String::new();
        let s = d.summary();
        assert_eq!(s.options, 1);
        assert_eq!(s.missing, vec!["B".to_owned()]);
    }

    #[test]
    fn the_tree_lists_children_in_batch_order() {
        let mut d = PlanData {
            root_id: "t_r".into(),
            nodes: vec![
                node("t_r", None, "root"),
                node("t_z", Some("t_r"), "整合与最终验证"),
                node("t_a", Some("t_r"), "A"),
                node("t_a1", Some("t_a"), "A1"),
                node("t_b", Some("t_r"), "B"),
            ],
            ..PlanData::default()
        };
        for (i, w) in [(1, 2), (2, 0), (4, 1)] {
            d.nodes[i].wave = Some(w);
        }
        let order: Vec<&str> = d.ordered().iter().map(|n| n.title.as_str()).collect();
        assert_eq!(order, ["root", "A", "A1", "B", "整合与最终验证"]);
    }

    #[test]
    fn facts_and_authors() {
        let mut n = node("t_a", Some("t_r"), "A");
        n.model = Some("sonnet".into());
        n.size = Some("M".into());
        n.wave = Some(0);
        let none = Inherited::default();
        assert_eq!(
            plan_facts(&n, &none, Some("haiku")),
            "sonnet · 大小 M · 批次 1"
        );
        n.model = None;
        assert_eq!(
            plan_facts(&n, &none, Some("haiku")),
            "haiku（默认） · 大小 M · 批次 1"
        );
        assert_eq!(plan_facts(&n, &none, None), "大小 M · 批次 1");
        // #604: the root's choice reaches a node that sets none.
        let mut tree = PlanData::default();
        let mut root = node("t_r", None, "root");
        root.model = Some("haiku".into());
        root.effort = Some("high".into());
        tree.nodes = vec![root, n.clone()];
        assert_eq!(
            plan_facts(&n, &tree.inherited("t_a"), Some("sonnet")),
            "haiku（继承） · high（继承） · 大小 M · 批次 1"
        );
        let mut d = PlanData::default();
        d.runs.insert(
            "r_1".into(),
            RunInfo {
                id: "r_1".into(),
                role: "worker".into(),
                purpose: Some("plan_check".into()),
                ..RunInfo::default()
            },
        );
        assert_eq!(d.author("user"), "你");
        assert_eq!(d.author("run:r_1"), "计划检查");
        assert_eq!(d.author("run:r_2"), "agent");
        assert_eq!(d.author("captain"), "Quoll");
    }

    #[test]
    fn parses_plan_get_and_threads() {
        let doc: PlanDoc = serde_json::from_value(serde_json::json!({
            "plan": {"rootTaskId": "t_1", "prose": "p", "version": 2, "approvedAt": null, "approvedBy": null},
            "markdown": "# x\n",
            "sections": [{"taskId": "t_1", "field": "plan_prose", "line": 2, "col": 0}]
        }))
        .unwrap();
        assert_eq!(doc.prose(), "p");
        assert_eq!(doc.sections[0].field, Field::PlanProse);
        let t: Thread = serde_json::from_value(serde_json::json!({
            "id": "ct_1", "rootId": "t_1", "taskId": "t_1", "field": "brief", "quote": "q",
            "prefix": "", "suffix": "", "anchor": {"start": 0, "end": 1}, "label": null,
            "state": "open", "comments": [{"id": "c_1", "threadId": "ct_1", "author": "user", "body": "x", "createdAt": "2026-01-01T00:00:00Z"}],
            "createdAt": "2026-01-01T00:00:00Z", "updatedAt": "2026-01-01T00:00:00Z"
        }))
        .unwrap();
        assert_eq!(t.anchor, Some(Anchor { start: 0, end: 1 }));
    }
}
