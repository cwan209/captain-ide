//! The archive page's data and its delete flow: a delete is
//! a dry run first (what would go), then an explicit confirm. Any other action takes it back.

use std::collections::{HashMap, HashSet};

use serde_json::Value;

use crate::store::model::{Node, unix_seconds, usd};
use crate::views::captain::chat::stamp;
use crate::{t, tf};

/// An archived main task: the root and its subtree, depth-first.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub root: Node,
    /// The title of the task it was a part of: subtasks of two trees may have the same name.
    pub part_of: Option<String>,
    /// The task that does its work now: a leader put it into that one.
    pub merged_into: Option<String>,
    pub kids: Vec<(usize, Node)>,
}

/// Groups `task.tree --includeArchived` nodes into archived roots with their subtrees, the one
/// archived last first. A node archived under an archived parent belongs to that parent's entry.
#[must_use]
pub fn entries(nodes: &[Node]) -> Vec<Entry> {
    // Looked up, not searched for: thousands of archived tasks held the window for each answer.
    let archived: HashSet<&str> = nodes
        .iter()
        .filter(|n| n.archived_at.is_some())
        .map(|n| n.id.as_str())
        .collect();
    let titles: HashMap<&str, &str> = nodes
        .iter()
        .map(|n| (n.id.as_str(), n.title.as_str()))
        .collect();
    let mut under: HashMap<&str, Vec<&Node>> = HashMap::new();
    for n in nodes {
        if let Some(p) = n.parent_id.as_deref() {
            under.entry(p).or_default().push(n);
        }
    }
    let took_over: HashMap<&str, &str> = nodes
        .iter()
        .flat_map(|n| n.taken_over().map(|id| (id, n.title.as_str())))
        .collect();
    let under = |id: &str| under.get(id).into_iter().flatten().copied();
    let mut out: Vec<Entry> = nodes
        .iter()
        .filter(|n| {
            n.archived_at.is_some() && n.parent_id.as_deref().is_none_or(|p| !archived.contains(p))
        })
        .map(|r| {
            let mut kids: Vec<(usize, Node)> = Vec::new();
            // Pre-order: a node is emitted when popped, its children pushed in reverse after it.
            let mut stack: Vec<(usize, &Node)> = under(&r.id).map(|n| (1, n)).collect();
            stack.reverse();
            while let Some((depth, n)) = stack.pop() {
                // A parent loop in bad data would repeat forever.
                if n.id == r.id || kids.iter().any(|(_, k)| k.id == n.id) {
                    continue;
                }
                kids.push((depth, n.clone()));
                let mut next: Vec<(usize, &Node)> = under(&n.id).map(|k| (depth + 1, k)).collect();
                next.reverse();
                stack.extend(next);
            }
            let parent = r.parent_id.as_deref();
            Entry {
                root: r.clone(),
                part_of: parent.and_then(|p| titles.get(p)).map(|t| (*t).to_owned()),
                merged_into: took_over.get(r.id.as_str()).map(|t| (*t).to_owned()),
                kids,
            }
        })
        .collect();
    out.sort_by(|a, b| b.root.archived_at.cmp(&a.root.archived_at));
    out
}

impl Entry {
    /// `12月20日 09:02 · 3 个任务 · $0.41`: when it was archived, how much work and what it cost,
    /// and for a subtask the task it was a part of.
    #[must_use]
    pub fn meta(&self, now: i64) -> String {
        let at = self.root.archived_at.as_deref().and_then(unix_seconds);
        let tasks = self.kids.len() + 1;
        let s = if tasks == 1 { "" } else { "s" };
        let b = &self.root.badges;
        [
            at.map(|at| stamp(at, now)),
            Some(tf!("{tasks} 个任务", "{tasks} task{s}")),
            (b.cost_usd > 0.).then(|| usd(b.cost_usd, b.cost_is_estimate)),
            self.part_of
                .as_deref()
                .map(|title| tf!("属于「{title}」", "part of “{title}”")),
            self.merged_into
                .as_deref()
                .map(|title| tf!("并入了「{title}」", "merged into “{title}”")),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join(" · ")
    }
}

/// What the page asks the host to call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// `task.unarchive`.
    Restore(String),
    /// `task.delete` as a dry run, to show what would go.
    Preview(String),
    /// `task.delete`, confirmed. The daemon refuses while there is uncommitted work, and names it.
    Delete(String),
    /// The same with force, once the person has seen which files go.
    Discard(String),
}

/// The page's state between daemon answers.
#[derive(Debug, Default)]
pub struct Archive {
    pub entries: Vec<Entry>,
    pub selected: Option<String>,
    /// Armed for deletion: root id and what the dry run said would go.
    pub armed: Option<(String, String)>,
    /// Why the last thing asked for did not happen.
    pub notice: Option<String>,
}

impl Archive {
    /// New data from the daemon; a selection or armed delete whose entry went away is dropped.
    pub fn set(&mut self, entries: Vec<Entry>) {
        let has = |id: &str| entries.iter().any(|e| e.root.id == id);
        if self.selected.as_deref().is_some_and(|id| !has(id)) {
            self.selected = None;
        }
        if self.armed.as_ref().is_some_and(|(id, _)| !has(id)) {
            self.armed = None;
        }
        self.entries = entries;
    }

    pub fn restore(&mut self, id: &str) -> Act {
        self.armed = None;
        Act::Restore(id.to_owned())
    }

    /// The delete button: asks what would go, or takes the question back when it is open already.
    pub fn ask(&mut self, id: &str) -> Option<Act> {
        match self.armed.take() {
            Some((armed, _)) if armed == id => None,
            _ => Some(Act::Preview(id.to_owned())),
        }
    }

    /// Delete for good: only what the open question named.
    pub fn confirm(&mut self) -> Option<Act> {
        self.armed.take().map(|(id, _)| Act::Delete(id))
    }

    pub fn armed_with(&mut self, id: &str, dry_run: &Value) {
        self.armed = Some((id.to_owned(), summary(dry_run)));
    }

    #[must_use]
    pub fn title(&self, id: &str) -> String {
        self.entries
            .iter()
            .find(|e| e.root.id == id)
            .map_or_else(String::new, |e| e.root.title.clone())
    }
}

/// `会删掉 2 个任务（仓库 x）、1 次运行和它们的日志；注意：…` from a `task.delete` dry run. Repositories
/// and folders go by name, not by path.
#[must_use]
pub fn summary(r: &Value) -> String {
    let n = |k: &str| r.get(k).and_then(Value::as_u64).unwrap_or(0);
    let len = |k: &str| r.get(k).and_then(Value::as_array).map_or(0, Vec::len);
    let name = |p: &str| {
        p.trim_end_matches('/')
            .rsplit('/')
            .next()
            .map(str::to_owned)
    };
    let warn: Vec<String> = [
        (
            "dirtyWorktrees",
            t!("个任务有没提交的改动", "with uncommitted changes"),
            t!("个任务有没提交的改动", "with uncommitted changes"),
        ),
        (
            "unmergedBranches",
            t!("个分支未合并", "unmerged branch"),
            t!("个分支未合并", "unmerged branches"),
        ),
        (
            "openPrs",
            t!("个 PR 还开着", "open PR"),
            t!("个 PR 还开着", "open PRs"),
        ),
    ]
    .iter()
    .filter(|(k, ..)| len(k) > 0)
    .map(|(k, one, many)| format!("{} {}", len(k), if len(k) == 1 { one } else { many }))
    .collect();
    let place = match (
        r.get("repo").and_then(Value::as_str).and_then(name),
        r.get("dir").and_then(Value::as_str).and_then(name),
    ) {
        (Some(repo), _) => tf!("（仓库 {repo}）", " (repo {repo})"),
        (None, Some(dir)) => tf!("（无仓库，目录 {dir}）", " (no repo, folder {dir})"),
        _ => String::new(),
    };
    let warn = if warn.is_empty() {
        String::new()
    } else {
        tf!("；注意：{}", "; note: {}", warn.join(t!("，", ", ")))
    };
    let (tasks, runs) = (n("tasks"), n("runs"));
    let s = |n: u64| if n == 1 { "" } else { "s" };
    let (ts, rs) = (s(tasks), s(runs));
    let kept = match n("lessons") {
        0 => String::new(),
        n => tf!(
            "。从它记下的 {n} 条经验还在，不想要就去资料里丢掉",
            ". The lessons from it stay ({n}); drop them in the Library if you want"
        ),
    };
    tf!(
        "会删掉 {tasks} 个任务{place}、{runs} 次运行和它们的日志{warn}{kept}",
        "Deletes {tasks} task{ts}{place}, {runs} run{rs} and the logs{warn}{kept}"
    )
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
