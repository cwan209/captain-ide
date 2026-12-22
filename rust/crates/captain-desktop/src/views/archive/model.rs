//! The archive page's data and its delete flow, as the TUI's `archived.rs` has them: a delete is
//! a dry run first (what would go), then a second, explicit confirm. Any other action disarms it.

use serde_json::Value;

use crate::store::model::Node;
use crate::views::task::leftovers::{self, Left};
use crate::{t, tf};

/// An archived main task: the root and its subtree, depth-first.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    pub root: Node,
    pub kids: Vec<(usize, Node)>,
}

/// Groups `task.tree --includeArchived` nodes into archived roots with their subtrees. A node
/// archived under an archived parent belongs to that parent's entry.
#[must_use]
pub fn entries(nodes: &[Node]) -> Vec<Entry> {
    let archived = |id: &str| nodes.iter().any(|n| n.id == id && n.archived_at.is_some());
    nodes
        .iter()
        .filter(|n| n.archived_at.is_some() && n.parent_id.as_deref().is_none_or(|p| !archived(p)))
        .map(|r| {
            let mut kids: Vec<(usize, Node)> = Vec::new();
            // Pre-order: a node is emitted when popped, its children pushed in reverse after it.
            let mut stack: Vec<(usize, &Node)> = under(nodes, &r.id).map(|n| (1, n)).collect();
            stack.reverse();
            while let Some((depth, n)) = stack.pop() {
                // A parent loop in bad data would repeat forever.
                if n.id == r.id || kids.iter().any(|(_, k)| k.id == n.id) {
                    continue;
                }
                kids.push((depth, n.clone()));
                let mut next: Vec<(usize, &Node)> =
                    under(nodes, &n.id).map(|k| (depth + 1, k)).collect();
                next.reverse();
                stack.extend(next);
            }
            Entry {
                root: r.clone(),
                kids,
            }
        })
        .collect()
}

fn under<'a>(nodes: &'a [Node], id: &'a str) -> impl Iterator<Item = &'a Node> {
    nodes
        .iter()
        .filter(move |n| n.parent_id.as_deref() == Some(id))
}

/// What the page asks the host to call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Act {
    /// `task.unarchive`.
    Restore(String),
    /// `task.delete` as a dry run, to show what would go.
    Preview(String),
    /// `task.delete` with force, confirmed.
    Delete(String),
}

/// A delete that waits for its second press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Armed {
    pub id: String,
    /// What the dry run said would go.
    pub text: String,
    /// The uncommitted files that go with it.
    pub left: Vec<Left>,
}

/// The page's state between daemon answers.
#[derive(Debug, Default)]
pub struct Archive {
    pub entries: Vec<Entry>,
    pub selected: Option<String>,
    pub armed: Option<Armed>,
    /// The last result, and whether it was an error.
    pub notice: Option<(String, bool)>,
}

impl Archive {
    /// New data from the daemon; a selection or armed delete whose entry went away is dropped.
    pub fn set(&mut self, entries: Vec<Entry>) {
        let has = |id: &str| entries.iter().any(|e| e.root.id == id);
        if self.selected.as_deref().is_some_and(|id| !has(id)) {
            self.selected = None;
        }
        if self.armed.as_ref().is_some_and(|a| !has(&a.id)) {
            self.armed = None;
        }
        self.entries = entries;
    }

    pub fn restore(&mut self, id: &str) -> Act {
        self.armed = None;
        Act::Restore(id.to_owned())
    }

    /// The delete button (or `D`): the first press previews, a press on the same armed entry
    /// deletes.
    pub fn delete(&mut self, id: &str) -> Act {
        match self.armed.take() {
            Some(a) if a.id == id => Act::Delete(id.to_owned()),
            _ => Act::Preview(id.to_owned()),
        }
    }

    pub fn armed_with(&mut self, id: &str, dry_run: &Value) {
        self.armed = Some(Armed {
            id: id.to_owned(),
            text: summary(dry_run),
            left: self.left(id, dry_run),
        });
    }

    fn left(&self, id: &str, dry_run: &Value) -> Vec<Left> {
        let entry = self.entries.iter().find(|e| e.root.id == id);
        let title = |task: &str| {
            let e = entry?;
            std::iter::once(&e.root)
                .chain(e.kids.iter().map(|(_, k)| k))
                .find(|n| n.id == task)
                .map(|n| n.title.clone())
        };
        let mut left = leftovers::parse(dry_run);
        for l in &mut left {
            if let Some(t) = title(&l.task_id) {
                l.title = t;
            }
        }
        left
    }

    /// Esc: takes an armed delete back. Returns whether there was one, so Esc closes the page only
    /// when nothing is armed (TUI #264).
    pub fn disarm(&mut self) -> bool {
        self.armed.take().is_some()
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
            t!(
                "个任务有没提交的改动，会一起删掉",
                "with uncommitted changes, which go too"
            ),
            t!(
                "个任务有没提交的改动，会一起删掉",
                "with uncommitted changes, which go too"
            ),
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
    tf!(
        "会删掉 {tasks} 个任务{place}、{runs} 次运行和它们的日志{warn}",
        "Deletes {tasks} task{ts}{place}, {runs} run{rs} and the logs{warn}"
    )
}

#[cfg(test)]
#[path = "model_tests.rs"]
mod tests;
