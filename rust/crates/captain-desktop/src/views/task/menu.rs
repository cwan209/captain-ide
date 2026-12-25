//! The task right-click menu, one for the whole app: the task page's tree, the sidebar (H), the
//! tree diagram (D) and the home table all show these entries and run these calls. Same actions and
//! the same daemon methods as the TUI's `m` menu (`captain-cli/src/panel/task/tree.rs`); what
//! differs is the shape: a desktop menu greys what it can't do instead of erroring, each entry has a
//! single-key shortcut, and the TUI's one-line prompts become forms ([`Form`]).
//!
//! Platform-free on purpose: Linux CI tests every rule here; the GPUI menu only draws [`entries`]
//! and hands the chosen [`Item`] to [`calls::action`].

use std::collections::HashSet;

use crate::store::model::{Data, Node, Run};
use crate::t;
use crate::views::task::pick::choices;
use calls::Pick;

pub mod calls;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Item {
    Start,
    Stop,
    Rerun,
    Verify,
    Child,
    Eval,
    Browser,
    /// The task's code in the person's editor or IDE (Luke 12/21).
    Editor,
    Edit,
    /// Where the tree works; Captain picked it (⌘N does not ask).
    Repo,
    Move,
    Dep,
    Done,
    Blocked,
    Cancel,
    Resume,
    Reopen,
    Archive,
    Delete,
}

const ALL: [Item; 19] = [
    Item::Start,
    Item::Stop,
    Item::Rerun,
    Item::Verify,
    Item::Child,
    Item::Eval,
    Item::Browser,
    Item::Editor,
    Item::Edit,
    Item::Repo,
    Item::Move,
    Item::Dep,
    Item::Done,
    Item::Blocked,
    Item::Cancel,
    Item::Resume,
    Item::Reopen,
    Item::Archive,
    Item::Delete,
];

impl Item {
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Start => t!("启动运行", "Start run"),
            Self::Stop => t!("停止运行", "Stop run"),
            Self::Rerun => t!("换模型重跑…", "Rerun with another model…"),
            Self::Verify => t!("开始验收", "Verify (run verifier)"),
            Self::Child => t!("加子任务…", "Add subtask…"),
            Self::Eval => t!("评测模型…", "Eval models…"),
            Self::Browser => t!("打开浏览器", "Open browser"),
            Self::Editor => t!("在编辑器中打开代码", "Open code in editor"),
            Self::Edit => t!(
                "编辑标题、说明、完成条件、模型…",
                "Edit title, brief, acceptance, model…"
            ),
            Self::Repo => t!("换仓库…", "Change repo…"),
            Self::Move => t!("移到别的任务下…", "Move under another task…"),
            Self::Dep => t!("设依赖：哪个先做…", "Set dependency: which goes first…"),
            Self::Done => t!("标为完成", "Mark done"),
            Self::Blocked => t!("暂停", "Pause"),
            Self::Resume => t!("继续", "Resume"),
            Self::Cancel => t!("取消任务", "Cancel task"),
            Self::Reopen => t!("重新打开", "Reopen"),
            Self::Archive => t!("归档…", "Archive…"),
            Self::Delete => t!("删除…", "Delete…"),
        }
    }

    /// The single key that picks the entry while the menu is open: lower case (`ui::menu` folds
    /// case). Unique within a menu: Start and Stop never show together, nor do
    /// Resume and Reopen.
    #[must_use]
    pub const fn key(self) -> char {
        match self {
            Self::Start | Self::Stop => 's',
            Self::Rerun => 'r',
            Self::Verify => 'v',
            Self::Child => 'n',
            // 评 (píng): e, v, a and l, the letters of Eval, are Edit, Verify, Archive and Dep.
            Self::Eval => 'p',
            Self::Browser => 'w',
            Self::Editor => 'i',
            Self::Edit => 'e',
            Self::Repo => 'g',
            Self::Move => 'm',
            Self::Dep => 'l',
            Self::Done => 'd',
            Self::Blocked => 'b',
            Self::Cancel => 'c',
            Self::Resume | Self::Reopen => 'o',
            Self::Archive => 'a',
            Self::Delete => 'x',
        }
    }

    /// What `ui::menu` handlers match on and driver scripts click (`menu-<id>`).
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Rerun => "rerun",
            Self::Verify => "verify",
            Self::Child => "child",
            Self::Eval => "eval",
            Self::Browser => "browser",
            Self::Editor => "editor",
            Self::Edit => "edit",
            Self::Repo => "repo",
            Self::Move => "move",
            Self::Dep => "dep",
            Self::Done => "done",
            Self::Blocked => "blocked",
            Self::Cancel => "cancel",
            Self::Resume => "resume",
            Self::Reopen => "reopen",
            Self::Archive => "archive",
            Self::Delete => "delete",
        }
    }

    /// The entry a `ui::menu` pick names.
    #[must_use]
    pub fn from_id(id: &str) -> Option<Self> {
        ALL.into_iter().find(|i| i.id() == id)
    }

    /// Entries are drawn in groups with a separator between them: run, plan, state, throw away.
    #[must_use]
    pub const fn group(self) -> u8 {
        match self {
            Self::Start
            | Self::Stop
            | Self::Rerun
            | Self::Verify
            | Self::Eval
            | Self::Browser
            | Self::Editor => 0,
            Self::Child | Self::Edit | Self::Repo | Self::Move | Self::Dep => 1,
            Self::Done | Self::Blocked | Self::Cancel | Self::Resume | Self::Reopen => 2,
            Self::Archive | Self::Delete => 3,
        }
    }

    /// Drawn as a destructive entry; never preselected.
    #[must_use]
    pub const fn destructive(self) -> bool {
        matches!(self, Self::Delete)
    }

    /// What a draft can't do before its plan is approved (TUI `draft_hidden`).
    const fn draft_hidden(self) -> bool {
        matches!(
            self,
            Self::Start
                | Self::Rerun
                | Self::Done
                | Self::Verify
                | Self::Cancel
                | Self::Blocked
                | Self::Eval
        )
    }
}

/// One menu line. `disabled` says why when the entry shows greyed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub item: Item,
    pub disabled: Option<&'static str>,
}

/// The run a stop or rerun acts on.
#[must_use]
pub fn live_run<'a>(d: &'a Data, n: &Node) -> Option<&'a Run> {
    n.current_run_id
        .as_ref()
        .and_then(|id| d.runs.get(id))
        .filter(|r| is_live(r))
}

/// The protocol's terminal states: an interrupted run has ended too.
#[must_use]
pub fn is_live(r: &Run) -> bool {
    r.ended_at.is_none() && !matches!(r.state.as_str(), "exited" | "killed" | "interrupted")
}

/// The node and everything under it, archived children included.
#[must_use]
pub fn subtree<'a>(d: &'a Data, id: &str) -> Vec<&'a Node> {
    let mut out = Vec::new();
    let mut stack = vec![id.to_owned()];
    while let Some(cur) = stack.pop() {
        if let Some(n) = d.node(&cur) {
            out.push(n);
        }
        stack.extend(
            d.nodes
                .iter()
                .filter(|n| n.parent_id.as_deref() == Some(cur.as_str()))
                .map(|n| n.id.clone()),
        );
    }
    out
}

/// Live runs in the node's subtree: what archive and delete stop first.
#[must_use]
pub fn subtree_live_runs<'a>(d: &'a Data, n: &Node) -> Vec<&'a Run> {
    let ids: HashSet<&str> = subtree(d, &n.id).iter().map(|x| x.id.as_str()).collect();
    let mut runs: Vec<&Run> = d
        .runs
        .values()
        .filter(|r| is_live(r) && r.task_id.as_deref().is_some_and(|t| ids.contains(t)))
        .collect();
    runs.sort_by(|a, b| a.id.cmp(&b.id));
    runs
}

/// Whether a leader works on `n`, not a worker: a top-level task with subtasks. A worker started on
/// it did the whole tree's work again by itself, beside the subtasks (exploratory test, 12/23).
#[must_use]
pub fn led(d: &Data, n: &Node) -> bool {
    n.parent_id.is_none() && d.children(&n.id).next().is_some()
}

/// Whether some of its subtasks are still to be done.
#[must_use]
pub fn open_below(d: &Data, n: &Node) -> bool {
    d.children(&n.id).any(|c| !closed(c))
}

fn closed(n: &Node) -> bool {
    matches!(n.intent.as_str(), "done" | "cancelled")
}

/// The menu for `n`, in draw order; group changes are where separators go.
#[must_use]
pub fn entries(d: &Data, n: &Node) -> Vec<Entry> {
    let mut items = Vec::new();
    if live_run(d, n).is_some() {
        items.push(Item::Stop);
    } else if !closed(n) && n.intent != "blocked" {
        items.push(Item::Start);
    }
    items.extend([
        Item::Rerun,
        Item::Verify,
        Item::Eval,
        Item::Browser,
        Item::Editor,
    ]);
    items.extend([Item::Child, Item::Edit]);
    // Subtasks work where their tree does.
    if n.parent_id.is_none() {
        items.push(Item::Repo);
    }
    items.extend([Item::Move, Item::Dep]);
    if closed(n) {
        items.push(Item::Reopen);
    } else {
        items.push(Item::Done);
        // A blocked task is paused with its subtree (#663): back to todo, the tree goes on.
        if n.intent == "blocked" {
            items.push(Item::Resume);
        } else {
            items.push(Item::Blocked);
        }
        items.push(Item::Cancel);
    }
    items.extend([Item::Archive, Item::Delete]);
    if n.phase == "draft" {
        items.retain(|i| !i.draft_hidden());
    }
    let parent = d.children(&n.id).next().is_some();
    let archiving = d.is_archiving(&n.id);
    items
        .into_iter()
        .map(|item| Entry {
            item,
            disabled: match item {
                Item::Start | Item::Stop | Item::Resume | Item::Archive | Item::Delete
                    if archiving =>
                {
                    Some(t!("正在归档", "It is being archived"))
                }
                Item::Start | Item::Rerun => {
                    (n.parent_id.is_some() && open_below(d, n)).then_some(t!(
                        "它由子任务来做：启动要跑的那个子任务",
                        "Its subtasks do the work: start the one you want to run"
                    ))
                }
                // It ran, and its verdict changed nothing.
                Item::Verify => (n.intent == "cancelled")
                    .then_some(t!("已取消：先重新打开", "Cancelled: reopen it first")),
                Item::Eval => parent.then_some(t!(
                    "评测只对叶子任务：有子任务的任务组合太多",
                    "Eval is for leaf tasks only: a task with subtasks has too many combinations"
                )),
                Item::Move => nothing_to_pick(d, n, Pick::Move).then_some(t!(
                    "这棵树里没有能移到的任务",
                    "No task in this tree to move it under"
                )),
                Item::Dep => nothing_to_pick(d, n, Pick::Dep).then_some(t!(
                    "这棵树里没有别的任务可等：依赖只能设在同一棵树里",
                    "No other task in this tree to wait for: dependencies stay within one tree"
                )),
                _ => None,
            },
        })
        .collect()
}

/// A picker whose every row is greyed (a lone top-level task lists only itself, #670): grey the
/// entry instead of opening a list with nothing to choose.
fn nothing_to_pick(d: &Data, n: &Node, pick: Pick) -> bool {
    choices(d, n, pick).iter().all(|c| c.refused.is_some())
}

/// The entry `key` picks in `n`'s menu, if any and not greyed.
#[must_use]
pub fn by_key(d: &Data, n: &Node, key: char) -> Option<Item> {
    entries(d, n)
        .into_iter()
        .find(|e| e.item.key() == key && e.disabled.is_none())
        .map(|e| e.item)
}

#[cfg(test)]
mod tests;
