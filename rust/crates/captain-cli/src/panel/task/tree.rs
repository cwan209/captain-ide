//! Tab 1 of the task page: the root's tree with progress, the selected node's detail under it,
//! the `m` action menu and in-place plan editing (#163): `s`/`o`/`E` step size, model and effort,
//! `+` adds a child, `M`…`M` moves, `b`…`b` adds or removes a dependency, `d d` deletes a draft
//! subtree or archives one that was approved or ran, `t` verifies.
//!
//! The plan tab edits the same tree: it keeps a [`TreeView`] of its own and hands it the keys
//! ([`TreeView::edit_key`]), replies and prompt answers, so both tabs edit alike.

use std::collections::{HashMap, HashSet, VecDeque};

use crossterm::event::{KeyCode, KeyEvent};
use serde_json::json;

use super::asks::NeedsYou;
use super::{Cx, Effect};
use crate::panel::model::{Data, Node};

/// Plan-time fields edited in place: each key steps to the next value; past the last comes back
/// to null, the default (config or the parent's).
const MODELS: [&str; 3] = ["haiku", "sonnet", "opus"];
/// What `claude --effort` takes.
const EFFORTS: [&str; 5] = ["low", "medium", "high", "xhigh", "max"];
const SIZES: [&str; 3] = ["S", "M", "L"];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Field {
    Model,
    Effort,
    Size,
}

impl Field {
    const fn name(self) -> &'static str {
        match self {
            Self::Model => "模型",
            Self::Effort => "effort",
            Self::Size => "大小",
        }
    }

    const fn key(self) -> &'static str {
        match self {
            Self::Model => "model",
            Self::Effort => "effort",
            Self::Size => "size",
        }
    }

    const fn cycle(self) -> &'static [&'static str] {
        match self {
            Self::Model => &MODELS,
            Self::Effort => &EFFORTS,
            Self::Size => &SIZES,
        }
    }
}

/// The value after `cur`; an unknown value (a full model id typed by hand) starts over.
fn next_in(cycle: &[&'static str], cur: Option<&str>) -> Option<&'static str> {
    match cur {
        None => cycle.first().copied(),
        Some(c) => match cycle.iter().position(|x| *x == c) {
            Some(i) => cycle.get(i + 1).copied(),
            None => cycle.first().copied(),
        },
    }
}

/// A node as this view last wrote it: quick presses step from here, not from a stale screen.
#[derive(Debug, Clone, Default)]
struct Written {
    version: u64,
    model: Option<String>,
    effort: Option<String>,
    size: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MarkKind {
    Move,
    Dep,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Mark {
    kind: MarkKind,
    id: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item {
    Stop,
    Start,
    Rerun,
    Reopen,
    Done,
    Cancel,
    Blocked,
    Verify,
    Eval,
    Child,
    Rename,
    Brief,
    Acceptance,
    Model,
    Move,
    Dep,
    Archive,
    Delete,
    ArchiveForce,
}

impl Item {
    const fn label(self) -> &'static str {
        match self {
            Self::Stop => "停止 run",
            Self::Start => "启动 run",
            Self::Rerun => "换模型重跑…",
            Self::Reopen => "重新打开",
            Self::Done => "标为完成",
            Self::Cancel => "取消任务",
            Self::Blocked => "标为卡住",
            Self::Verify => "验收（跑 verifier）",
            Self::Eval => "Eval（模型试验）…",
            Self::Child => "加子任务…",
            Self::Rename => "改名…",
            Self::Brief => "改 brief…",
            Self::Acceptance => "改验收标准…",
            Self::Model => "改模型…",
            Self::Move => "移到别的任务下",
            Self::Dep => "设依赖：它先做",
            Self::Archive => "归档…",
            Self::Delete => "删除…",
            Self::ArchiveForce => "归档，丢弃没提交的改动…",
        }
    }

    /// The menu reads as a column of buttons.
    const fn emoji(self) -> &'static str {
        match self {
            Self::Stop => "🛑",
            Self::Start => "🚀",
            Self::Rerun => "🔁",
            Self::Reopen => "🔓",
            Self::Done => "✅",
            Self::Cancel => "🚫",
            Self::Blocked => "🚧",
            Self::Verify => "🔍",
            Self::Child => "🌱",
            Self::Rename => "🔤",
            Self::Brief => "📄",
            Self::Acceptance => "🎯",
            Self::Model => "🧠",
            Self::Move => "📦",
            Self::Dep => "🔗",
            Self::Archive => "📥",
            Self::Delete => "❌",
            Self::ArchiveForce => "💥",
            Self::Eval => "🧪",
        }
    }

    /// What a draft can't do before its plan is approved: hidden from its menu.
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

    /// Model trials (§21.4) are for leaves only: on a task with children they show greyed.
    const fn eval(self) -> bool {
        matches!(self, Self::Eval)
    }
}

#[derive(Debug, Clone)]
struct Menu {
    task: String,
    items: Vec<Item>,
    sel: usize,
    /// Archive, delete, stopping a run and cancelling ask twice: the first ⏎ arms the item and
    /// says what would happen.
    armed: Option<Item>,
    /// What the first ⏎ warned about; the arming survives a change of the menu (a verifier run
    /// ending flips 启动/停止, a cancel lands) while that is unchanged or no run is left to stop.
    armed_text: Option<String>,
    /// The task has children: Eval is greyed.
    parent: bool,
    /// Each item's cells → item index, from the last draw (the menu can have two columns).
    hits: Vec<(ratatui::layout::Rect, usize)>,
}

#[derive(Debug, Default)]
pub struct TreeView {
    /// Folded nodes: a tree starts open, unlike the sidebar's list of main tasks.
    folded: HashSet<String>,
    /// Row y → node id, from the last draw.
    hits: Vec<(u16, String)>,
    menu: Option<Menu>,
    mark: Option<Mark>,
    /// `d` pressed once on this node (`delete:` or `archive:` + id); any other key disarms it.
    armed: Option<String>,
    written: HashMap<String, Written>,
    /// A field step is on its way; presses meanwhile queue so each steps from the one before.
    inflight: bool,
    queue: VecDeque<(String, Field)>,
    /// Run stops still to come back before a subtree can be deleted: task id → count.
    stopping: HashMap<String, usize>,
    /// What the selected node waits on, as a card above its detail (T3).
    asks: NeedsYou,
    /// The plan review card (T2) on the reviewed node.
    card: super::review::ReviewCard,
    /// What shipping the finished tree did, from the root's history (#266).
    shipped: super::ship::Shipped,
    /// `v`: the tree as boxes and lines instead of the indented list.
    graph: bool,
    diagram: diagram::Diagram,
}

/// Eval opens the trial tab's preset chooser on the task, default preset first (§21.3's
/// "Eval（quick）" + other presets + "Eval…" as one list: a page under the agent's terminal is
/// short, and three items pushed the menu's last ones off it). Greyed on a parent.
fn eval_item(task: &str, parent: bool) -> Effect {
    if parent {
        return Effect::error(vec![
            "Eval 只对叶子任务：有子任务的任务组合太多（§21.4）".into(),
        ]);
    }
    Effect::Many(vec![
        Effect::Select(task.to_owned()),
        Effect::Open {
            tab: super::trial::TITLE,
            cmd: "presets".into(),
        },
    ])
}

mod buttons;
mod diagram;
mod draw;
mod edit;
mod helpers;
mod keys;
#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests;
mod view;

pub use helpers::{cost_line, dep_refusal, is_verifying, usd, verdict_text};
use helpers::{live, live_run, subtree, to_line};

impl TreeView {
    fn rows<'a>(&self, cx: &Cx<'a>) -> Vec<(usize, &'a Node)> {
        let mut out = Vec::new();
        let mut skip_below: Option<usize> = None;
        for (depth, n) in cx.tree() {
            if let Some(d) = skip_below {
                if depth > d {
                    continue;
                }
                skip_below = None;
            }
            if self.folded.contains(&n.id) {
                skip_below = Some(depth);
            }
            out.push((depth, n));
        }
        out
    }

    fn step(&self, cx: &Cx<'_>, delta: isize) -> Effect {
        let rows = self.rows(cx);
        let cur = rows.iter().position(|(_, n)| n.id == cx.sel).unwrap_or(0);
        let next = cur
            .saturating_add_signed(delta)
            .min(rows.len().saturating_sub(1));
        rows.get(next)
            .map_or(Effect::None, |(_, n)| Effect::Select(n.id.clone()))
    }

    /// In groups (see `Item::group`): everyday first, what throws work away last.
    fn items(d: &Data, n: &Node) -> Vec<Item> {
        let closed = matches!(n.intent.as_str(), "done" | "cancelled");
        let mut out = Vec::new();
        if live_run(d, n).is_some() {
            out.push(Item::Stop);
        } else if !closed {
            out.push(Item::Start);
        }
        out.extend([Item::Verify, Item::Child, Item::Eval]);
        out.extend([
            Item::Rename,
            Item::Brief,
            Item::Acceptance,
            Item::Model,
            Item::Move,
            Item::Dep,
        ]);
        if closed {
            out.push(Item::Reopen);
        } else {
            out.push(Item::Done);
            if n.intent != "blocked" {
                out.push(Item::Blocked);
            }
            out.push(Item::Cancel);
        }
        out.push(Item::Rerun);
        out.extend([Item::Archive, Item::ArchiveForce, Item::Delete]);
        if n.phase == "draft" {
            out.retain(|i| !i.draft_hidden());
        }
        out
    }

    fn open_menu(&mut self, d: &Data, id: &str) {
        if let Some(n) = d.node(id) {
            self.menu = Some(Menu {
                task: n.id.clone(),
                items: Self::items(d, n),
                sel: 0,
                armed: None,
                armed_text: None,
                parent: d.children(&n.id).next().is_some(),
                hits: Vec::new(),
            });
        }
    }

    /// Live runs an armed item would stop: the node's own, or its subtree's for archive/delete.
    fn live_in(d: &Data, n: &Node, item: Item) -> usize {
        if matches!(item, Item::Archive | Item::Delete | Item::ArchiveForce) {
            let ids: HashSet<&str> = subtree(d, &n.id).iter().map(|x| x.id.as_str()).collect();
            d.runs
                .values()
                .filter(|r| live(r) && r.task_id.as_deref().is_some_and(|t| ids.contains(t)))
                .count()
        } else {
            usize::from(live_run(d, n).is_some())
        }
    }

    /// What a first ⏎ warned about, to tell whether a second one still confirms the same thing.
    fn consequence(d: &Data, n: &Node, item: Item) -> String {
        Self::interrupt_text(d, n, item)
            .unwrap_or_else(|| format!("{} live", Self::live_in(d, n, item)))
    }

    /// What the first ⏎ on an item that stops work says; None for the other items.
    fn interrupt_text(d: &Data, n: &Node, item: Item) -> Option<String> {
        let live = live_run(d, n).is_some();
        let t = &n.title;
        match item {
            Item::Stop => Some(format!(
                "再按 enter 停掉「{t}」的 run（agent 会被打断），Esc 不停"
            )),
            Item::Cancel if live => Some(format!(
                "再按 enter 取消「{t}」，正在跑的 run 会被停掉；Esc 不取消"
            )),
            Item::Cancel => Some(format!("再按 enter 取消「{t}」，Esc 不取消")),
            Item::Done if live => Some(format!(
                "再按 enter 把「{t}」标为完成，正在跑的 run 会被停掉；Esc 不改"
            )),
            _ => None,
        }
    }

    fn choose(&mut self, cx: &Cx<'_>) -> Effect {
        let Some(menu) = &mut self.menu else {
            return Effect::None;
        };
        let Some(item) = menu.items.get(menu.sel).copied() else {
            return Effect::None;
        };
        let Some(n) = cx.data.node(&menu.task).cloned() else {
            self.menu = None;
            return Effect::None;
        };
        if item.eval() {
            return eval_item(&n.id, self.menu.take().is_some_and(|m| m.parent));
        }
        if matches!(item, Item::Archive | Item::Delete | Item::ArchiveForce)
            && menu.armed != Some(item)
        {
            menu.armed = Some(item);
            menu.armed_text = Some(Self::consequence(cx.data, &n, item));
            return Self::arm(cx, &n, item);
        }
        // Stray typing that reaches the page (text meant for the agent) must not stop work.
        let interrupts = Self::interrupt_text(cx.data, &n, item);
        if let Some(text) = interrupts
            && menu.armed != Some(item)
        {
            menu.armed = Some(item);
            menu.armed_text = Some(Self::consequence(cx.data, &n, item));
            return Effect::error(vec![text]);
        }
        let title = n.title.clone();
        let version = self.latest(&n).version;
        let prompt = |label: String, tag: &str, initial: String| Effect::Prompt {
            label,
            tag: format!("{tag}:{}", n.id),
            initial,
        };
        let effect = match item {
            Item::Start => Effect::call(
                format!("启动「{title}」"),
                "run.start",
                json!({"taskId": n.id}),
            ),
            Item::Stop => live_run(cx.data, &n).map_or(Effect::None, |r| Effect::Call {
                label: format!("停止「{title}」的 run"),
                method: "run.stop",
                params: json!({"id": r.id}),
                confirmed: true,
                then: None,
            }),
            Item::Rerun => {
                let model = n
                    .current_run_id
                    .as_ref()
                    .and_then(|r| cx.data.runs.get(r))
                    .map(|r| r.model.clone())
                    .or_else(|| n.model.clone())
                    .unwrap_or_default();
                let label = if matches!(n.intent.as_str(), "done" | "cancelled") {
                    "重新打开，用这个模型重跑"
                } else if live_run(cx.data, &n).is_some() {
                    "停掉现在的 run，用这个模型重跑"
                } else {
                    "用这个模型重跑"
                };
                prompt(label.into(), "rerun", model)
            }
            Item::Done => self.intent(cx.data, &n, "done", "标为完成"),
            Item::Cancel => self.intent(cx.data, &n, "cancelled", "已取消"),
            Item::Blocked => self.intent(cx.data, &n, "blocked", "标为卡住"),
            Item::Reopen => self.intent(cx.data, &n, "todo", "重新打开"),
            Item::Verify => Effect::call(
                format!("验收「{title}」（verifier 跑完结果进树和等你）"),
                "task.verify",
                json!({"id": n.id}),
            ),
            Item::Eval => Effect::None,
            Item::Child => prompt(format!("「{title}」下加子任务"), "child", String::new()),
            Item::Rename => prompt("改名".into(), &format!("title:{version}"), title.clone()),
            Item::Brief => prompt(
                "改 brief（⌥enter 换行）".into(),
                &format!("brief:{version}"),
                to_line(&n.brief),
            ),
            Item::Acceptance => prompt(
                "改验收标准（⌥enter 换行）".into(),
                &format!("acceptance:{version}"),
                to_line(&n.acceptance),
            ),
            Item::Model => prompt(
                "改模型（haiku / sonnet / opus，空 = 默认）".into(),
                &format!("model:{version}"),
                n.model.clone().unwrap_or_default(),
            ),
            Item::Move => self.mark_or_move(cx, &n),
            Item::Dep => self.mark_or_block(cx, &n),
            Item::Archive => Self::archive_call(&n, false),
            Item::ArchiveForce => Self::archive_call(&n, true),
            Item::Delete => self.delete_subtree(cx, &n),
        };
        self.menu = None;
        effect
    }

    /// The first ⏎ on archive or delete: what would go, and how to confirm.
    fn arm(cx: &Cx<'_>, n: &Node, item: Item) -> Effect {
        let ids: HashSet<&str> = subtree(cx.data, &n.id)
            .iter()
            .map(|x| x.id.as_str())
            .collect();
        let lives = Self::live_in(cx.data, n, item);
        let stops = if lives > 0 {
            format!("，先停掉 {lives} 个 run")
        } else {
            String::new()
        };
        if item == Item::ArchiveForce {
            return Effect::error(vec![
                format!(
                    "归档 {} 个任务{stops}：工作区里没提交的改动会删掉，不能恢复（任务能恢复）。",
                    ids.len()
                ),
                "再按 enter 确认，Esc 取消".to_owned(),
            ]);
        }
        if item == Item::Archive {
            return Effect::error(vec![format!(
                "归档 {} 个任务{stops}（可以恢复）。再按 enter 确认归档，Esc 取消",
                ids.len()
            )]);
        }
        let first = Effect::error(vec![format!(
            "彻底删除 {} 个任务{stops}，不能恢复。再按 enter 确认彻底删除，Esc 取消",
            ids.len()
        )]);
        if lives > 0 {
            return first;
        }
        // A dry run says what would go (branches, worktrees, PRs) before the second press.
        Effect::Many(vec![
            first,
            Effect::Preview {
                tag: format!("preview:{}", n.id),
                method: "task.delete",
                params: json!({"id": n.id}),
            },
        ])
    }

    /// The daemon refuses to delete a subtree with live runs: stop them, then delete.
    fn delete_subtree(&mut self, cx: &Cx<'_>, n: &Node) -> Effect {
        let ids: HashSet<String> = subtree(cx.data, &n.id)
            .iter()
            .map(|x| x.id.clone())
            .collect();
        let stops: Vec<Effect> = cx
            .data
            .runs
            .values()
            .filter(|r| live(r) && r.task_id.as_ref().is_some_and(|t| ids.contains(t)))
            .map(|r| Effect::Call {
                label: "停止 run".into(),
                method: "run.stop",
                params: json!({"id": r.id, "force": true}),
                confirmed: true,
                then: Some(format!("delstop:{}", n.id)),
            })
            .collect();
        if stops.is_empty() {
            return Self::delete_now(n);
        }
        self.stopping.insert(n.id.clone(), stops.len());
        Effect::Many(stops)
    }

    fn delete_now(n: &Node) -> Effect {
        Effect::Call {
            label: format!("删除「{}」", n.title),
            method: "task.delete",
            params: json!({"id": n.id, "force": true}),
            confirmed: true,
            then: Some(format!("done:已彻底删除「{}」", n.title)),
        }
    }

    fn menu_key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Effect {
        let Some(menu) = &mut self.menu else {
            return Effect::None;
        };
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => {
                menu.sel = menu.sel.saturating_sub(1);
                menu.armed = None;
            }
            KeyCode::Down | KeyCode::Char('j') => {
                menu.sel = (menu.sel + 1).min(menu.items.len().saturating_sub(1));
                menu.armed = None;
            }
            KeyCode::Enter | KeyCode::Right => return self.choose(cx),
            // Any other letter is typing that was meant for somewhere else: leave the menu
            // rather than let a later ⏎ pick an item. The letter itself is dropped.
            _ => self.menu = None,
        }
        Effect::None
    }

    fn node_key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Effect {
        match k.code {
            KeyCode::Up | KeyCode::Char('k') => self.step(cx, -1),
            KeyCode::Down | KeyCode::Char('j') => self.step(cx, 1),
            KeyCode::Left | KeyCode::Char('h') => {
                if cx.data.children(cx.sel).next().is_some() && self.folded.insert(cx.sel.into()) {
                    return Effect::None;
                }
                cx.sel_node()
                    .and_then(|n| n.parent_id.clone())
                    .map_or(Effect::None, Effect::Select)
            }
            KeyCode::Right | KeyCode::Char('l') => {
                self.folded.remove(cx.sel);
                Effect::None
            }
            KeyCode::Char('m') => {
                self.armed = None;
                self.open_menu(cx.data, cx.sel);
                Effect::None
            }
            KeyCode::Enter => Effect::FocusAgent,
            // A draft with no review card is approved on the plan tab (#248): say so rather than
            // ignore the key.
            KeyCode::Char('y') if cx.sel_node().is_some_and(|n| n.phase == "draft") => {
                Effect::info("草稿在 plan 页批准：按 2，再按 y 两次")
            }
            _ => self.edit_key(k, cx).unwrap_or(Effect::None),
        }
    }
}
