//! Tab 1 of the task page: the root's tree with progress, the selected node's detail under it,
//! the `m` action menu and in-place plan editing (#163): `s`/`o`/`E` step size, model and effort,
//! `+` adds a child, `M`…`M` moves, `b`…`b` adds or removes a dependency, `d d` deletes a draft
//! subtree or archives one that was approved or ran, `t` verifies.
//!
//! The plan tab edits the same tree: it keeps a [`TreeView`] of its own and hands it the keys
//! ([`TreeView::edit_key`]), replies and prompt answers, so both tabs edit alike.

use std::collections::{HashMap, HashSet, VecDeque};

use captain_protocol::{CaptainError, ErrorCode};
use crossterm::event::{KeyCode, KeyEvent};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph};
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use super::asks::NeedsYou;
use super::{Cx, Effect, Mouse, View, dim};
use crate::panel::model::{Data, Node, Run, icon_of};
use crate::panel::sidebar::{error_lines, fit};
use crate::panel::wrap::{wrap_line, wrap_lines};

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
            Self::Child => "加子任务…",
            Self::Rename => "改名…",
            Self::Brief => "改 brief…",
            Self::Acceptance => "改验收标准…",
            Self::Model => "改模型…",
            Self::Move => "移到别的任务下（M）",
            Self::Dep => "设依赖：它先做（b）",
            Self::Archive => "归档…",
            Self::Delete => "删除…",
            Self::ArchiveForce => "归档，丢弃没提交的改动…",
        }
    }

    /// What a draft can't do before its plan is approved: hidden from its menu.
    const fn draft_hidden(self) -> bool {
        matches!(
            self,
            Self::Start | Self::Rerun | Self::Done | Self::Verify | Self::Cancel | Self::Blocked
        )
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
    /// Row y → item index, from the last draw.
    hits: Vec<(u16, usize)>,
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

/// `花费 $0.25（本节点 $0.050，其余是子任务）`, or None when nothing was spent.
#[must_use]
pub fn cost_line(n: &Node) -> Option<String> {
    let b = &n.badges;
    if b.cost_usd <= 0.0 {
        return None;
    }
    let total = usd(b.cost_usd, b.cost_is_estimate);
    Some(if (b.own_cost_usd - b.cost_usd).abs() < 1e-9 {
        format!("花费 {total}")
    } else if b.own_cost_usd <= 0.0 {
        format!("花费 {total}（全在子任务）")
    } else {
        format!(
            "花费 {total}（本节点 {}，其余是子任务）",
            usd(b.own_cost_usd, b.cost_is_estimate)
        )
    })
}

fn live(r: &Run) -> bool {
    // The protocol's terminal states (transitions.ts): an interrupted run has ended too.
    r.ended_at.is_none() && !matches!(r.state.as_str(), "exited" | "killed" | "interrupted")
}

fn is_plan_check(r: &Run) -> bool {
    r.purpose.as_deref() == Some("plan_check")
}

/// A verifier is checking the node's work right now.
#[must_use]
pub fn is_verifying(d: &Data, n: &Node) -> bool {
    d.runs.values().any(|r| {
        r.task_id.as_deref() == Some(&n.id) && r.role == "verifier" && !is_plan_check(r) && live(r)
    })
}

fn is_plan_checking(d: &Data, n: &Node) -> bool {
    d.runs
        .values()
        .any(|r| r.task_id.as_deref() == Some(&n.id) && is_plan_check(r) && live(r))
}

/// `PASS 2/2`, `FAIL 1/3 检查`.
#[must_use]
pub fn verdict_text(n: &Node) -> Option<String> {
    let v = n.verdict.as_ref()?;
    let score = match (v.passed, v.total) {
        (Some(p), Some(t)) => format!(" {p}/{t}"),
        _ => String::new(),
    };
    let stage = if v.stage == "commands" && v.result != "pass" {
        " 检查"
    } else {
        ""
    };
    Some(format!("{}{score}{stage}", v.result.to_uppercase()))
}

/// The node's live run (the one a stop or rerun acts on).
fn live_run<'a>(d: &'a Data, n: &Node) -> Option<&'a Run> {
    n.current_run_id
        .as_ref()
        .and_then(|id| d.runs.get(id))
        .filter(|r| live(r))
}

fn subtree<'a>(d: &'a Data, id: &str) -> Vec<&'a Node> {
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

/// Is `id` inside the subtree of `ancestor` (itself included)?
fn is_under(d: &Data, id: &str, ancestor: &str) -> bool {
    let mut at = Some(id.to_owned());
    while let Some(cur) = at {
        if cur == ancestor {
            return true;
        }
        at = d.node(&cur).and_then(|n| n.parent_id.clone());
    }
    false
}

/// task.addDep / task.move refusals in the TUI's words.
#[must_use]
pub fn dep_refusal(e: &CaptainError, verb: &str) -> String {
    let msg = &e.body.message;
    if msg.contains("deadlock") {
        format!("{verb}：会卡死，上级要等子任务都做完，子任务就不能再等上级")
    } else if msg.contains("cycle") {
        format!("{verb}：依赖会绕成一圈，谁都开始不了")
    } else if msg.contains("under itself") || msg.contains("own subtree") {
        format!("{verb}：不能移到它自己或它的子任务下面")
    } else {
        format!("{verb}：{msg}")
    }
}

/// Multi-line text in the one-line prompt: line breaks show as ⏎ and come back on save.
fn to_line(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', " ⏎ ")
}

fn from_line(text: &str) -> String {
    text.split('⏎')
        .map(|l| l.trim_matches(' '))
        .collect::<Vec<_>>()
        .join("\n")
}

fn delete_summary(r: &Value) -> String {
    let n = |k: &str| r.get(k).and_then(Value::as_u64).unwrap_or(0);
    let len = |k: &str| r.get(k).and_then(Value::as_array).map_or(0, Vec::len);
    let mut warn = Vec::new();
    if len("dirtyWorktrees") > 0 {
        warn.push(format!("{} 个工作区有未提交改动", len("dirtyWorktrees")));
    }
    if len("unmergedBranches") > 0 {
        warn.push(format!("{} 个分支未合并", len("unmergedBranches")));
    }
    if len("openPrs") > 0 {
        warn.push(format!("{} 个 PR 还开着", len("openPrs")));
    }
    let place = match (
        r.get("repo").and_then(Value::as_str),
        r.get("dir").and_then(Value::as_str),
    ) {
        (Some(repo), _) => format!("（仓库 {repo}）"),
        (None, Some(dir)) => format!("（无仓库，目录 {dir}）"),
        _ => String::new(),
    };
    let warn = if warn.is_empty() {
        String::new()
    } else {
        format!("；注意：{}", warn.join("，"))
    };
    format!(
        "会删掉 {} 个任务{place}、{} 个 run 和它们的日志{warn}",
        n("tasks"),
        n("runs")
    )
}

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

    fn items(d: &Data, n: &Node) -> Vec<Item> {
        let closed = matches!(n.intent.as_str(), "done" | "cancelled");
        let mut out = Vec::new();
        if live_run(d, n).is_some() {
            out.push(Item::Stop);
        } else if !closed {
            out.push(Item::Start);
        }
        out.push(Item::Rerun);
        if closed {
            out.push(Item::Reopen);
        } else {
            out.push(Item::Done);
            out.push(Item::Cancel);
            if n.intent != "blocked" {
                out.push(Item::Blocked);
            }
        }
        out.extend([
            Item::Verify,
            Item::Child,
            Item::Rename,
            Item::Brief,
            Item::Acceptance,
            Item::Model,
            Item::Move,
            Item::Dep,
            Item::Archive,
            Item::ArchiveForce,
            Item::Delete,
        ]);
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
                hits: Vec::new(),
            });
        }
    }

    /// The version to write against: the one this view just wrote, when newer than the screen.
    fn latest(&self, n: &Node) -> Written {
        match self.written.get(&n.id) {
            Some(w) if w.version > n.version => w.clone(),
            _ => Written {
                version: n.version,
                model: n.model.clone(),
                effort: n.effort.clone(),
                size: n.size.clone(),
            },
        }
    }

    fn cycle(&mut self, cx: &Cx<'_>, id: &str, field: Field) -> Effect {
        if self.inflight {
            self.queue.push_back((id.to_owned(), field));
            return Effect::None;
        }
        let Some(n) = cx.data.node(id) else {
            return Effect::None;
        };
        let cur = self.latest(n);
        let now = match field {
            Field::Model => cur.model.as_deref(),
            Field::Effort => cur.effort.as_deref(),
            Field::Size => cur.size.as_deref(),
        };
        let next = next_in(field.cycle(), now);
        self.inflight = true;
        Effect::Call {
            label: format!("改「{}」的{}", n.title, field.name()),
            method: "task.update",
            params: json!({"id": n.id, "expectVersion": cur.version,
                "patch": {field.key(): next}}),
            confirmed: false,
            then: Some(format!(
                "edit:「{}」{} → {}",
                n.title,
                field.name(),
                next.unwrap_or("默认")
            )),
        }
    }

    fn update(n: &Node, version: u64, patch: &Value, ok: &str) -> Effect {
        Effect::Call {
            label: format!("改「{}」", n.title),
            method: "task.update",
            params: json!({"id": n.id, "expectVersion": version, "patch": patch}),
            confirmed: false,
            then: Some(format!("save:{ok}")),
        }
    }

    fn intent(&self, d: &Data, n: &Node, to: &str, ok: &str) -> Effect {
        // The daemon stops a done or cancelled task's runs; say so, it surprised on the Mac mini.
        let stops = if live_run(d, n).is_some() && matches!(to, "done" | "cancelled") {
            "，正在跑的 run 会被停掉"
        } else {
            ""
        };
        Self::update(
            n,
            self.latest(n).version,
            &json!({"intent": to}),
            &format!("「{}」{ok}{stops}", n.title),
        )
    }

    /// `d` twice: a plan still being written goes for good; anything approved or ever run is
    /// archived, so its history stays.
    fn remove(&mut self, cx: &Cx<'_>, n: &Node) -> Effect {
        let sub = subtree(cx.data, &n.id);
        let ran = |id: &str| {
            cx.data
                .runs
                .values()
                .any(|r| r.task_id.as_deref() == Some(id))
        };
        let delete = sub.iter().all(|x| x.phase == "draft" && !ran(&x.id));
        let key = format!("{}:{}", if delete { "delete" } else { "archive" }, n.id);
        let kids = sub.len().saturating_sub(1);
        let what = if kids > 0 {
            format!("「{}」和下面 {kids} 个子任务", n.title)
        } else {
            format!("「{}」", n.title)
        };
        if self.armed.as_deref() != Some(key.as_str()) {
            self.armed = Some(key);
            return Effect::error(vec![if delete {
                format!("再按一次 d 删掉{what}（草稿，不能恢复）")
            } else {
                format!("再按一次 d 归档{what}（已批准或跑过，侧边栏 h 能恢复）")
            }]);
        }
        self.armed = None;
        if self
            .mark
            .as_ref()
            .is_some_and(|m| sub.iter().any(|x| x.id == m.id))
        {
            self.mark = None;
        }
        if delete {
            Effect::Call {
                label: format!("删掉{what}"),
                method: "task.delete",
                params: json!({"id": n.id}),
                confirmed: true,
                then: Some(format!("done:已删掉{what}")),
            }
        } else {
            Effect::Call {
                label: format!("归档{what}"),
                method: "task.archive",
                params: json!({"id": n.id, "stopRuns": true}),
                confirmed: false,
                then: Some(format!("done:已归档{what}（侧边栏 h 能恢复）")),
            }
        }
    }

    /// `M`: mark a node, then `M` on its new parent.
    fn mark_or_move(&mut self, cx: &Cx<'_>, n: &Node) -> Effect {
        let Some(mark) = self.mark.clone().filter(|m| m.kind == MarkKind::Move) else {
            self.mark = Some(Mark {
                kind: MarkKind::Move,
                id: n.id.clone(),
            });
            return Effect::info(format!(
                "📌 已标记「{}」：选新的上级再按 M，Esc 取消",
                n.title
            ));
        };
        if mark.id == n.id {
            self.mark = None;
            return Effect::info("已取消标记");
        }
        let Some(moving) = cx.data.node(&mark.id) else {
            self.mark = None;
            return Effect::None;
        };
        if is_under(cx.data, &n.id, &moving.id) {
            return Effect::error(vec![format!("不能把「{}」移到它自己下面", moving.title)]);
        }
        if moving.parent_id.as_deref() == Some(n.id.as_str()) {
            return Effect::error(vec![format!(
                "「{}」已经在「{}」下面了",
                moving.title, n.title
            )]);
        }
        self.mark = None;
        Effect::Call {
            label: "移动".into(),
            method: "task.move",
            params: json!({"id": moving.id, "expectVersion": self.latest(moving).version,
                "newParentId": n.id}),
            confirmed: false,
            then: Some(format!(
                "move:已把「{}」移到「{}」下面",
                moving.title, n.title
            )),
        }
    }

    /// `b`: mark the task that goes first, then `b` on the one that waits (again = undo).
    fn mark_or_block(&mut self, cx: &Cx<'_>, n: &Node) -> Effect {
        let Some(mark) = self.mark.clone().filter(|m| m.kind == MarkKind::Dep) else {
            self.mark = Some(Mark {
                kind: MarkKind::Dep,
                id: n.id.clone(),
            });
            return Effect::info(format!(
                "📌 「{}」先做：选要等它的任务再按 b，Esc 取消",
                n.title
            ));
        };
        if mark.id == n.id {
            self.mark = None;
            return Effect::info("已取消标记");
        }
        let Some(blocker) = cx.data.node(&mark.id) else {
            self.mark = None;
            return Effect::None;
        };
        let ids = json!({"blockerId": blocker.id, "blockedId": n.id});
        if cx
            .data
            .deps
            .iter()
            .any(|x| x.blocker_id == blocker.id && x.blocked_id == n.id)
        {
            self.mark = None;
            return Effect::Call {
                label: "去掉依赖".into(),
                method: "task.removeDep",
                params: ids,
                confirmed: false,
                then: Some(format!(
                    "done:已去掉：「{}」不再等「{}」",
                    n.title, blocker.title
                )),
            };
        }
        // Like M: a refused target keeps the mark, so another target can be tried.
        Effect::Call {
            label: "加依赖".into(),
            method: "task.addDep",
            params: ids,
            confirmed: false,
            then: Some(format!(
                "dep:「{}」现在等「{}」做完",
                n.title, blocker.title
            )),
        }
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
        if matches!(item, Item::Archive | Item::Delete | Item::ArchiveForce)
            && menu.armed != Some(item)
        {
            menu.armed = Some(item);
            return Self::arm(cx, &n, item);
        }
        // Stray typing that reaches the page (text meant for the agent) must not stop work.
        let interrupts = Self::interrupt_text(cx.data, &n, item);
        if let Some(text) = interrupts
            && menu.armed != Some(item)
        {
            menu.armed = Some(item);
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

    /// `task:model`.
    fn rerun_start(rest: &str) -> Effect {
        let (task, model) = rest.split_once(':').unwrap_or((rest, ""));
        Effect::Call {
            label: format!("用 {model} 重跑"),
            method: "run.start",
            params: json!({"taskId": task, "model": model}),
            confirmed: false,
            then: Some(format!("rerunstarted:{task}:{model}")),
        }
    }

    /// Forced: uncommitted work in the subtree's worktrees goes with them (#253).
    fn archive_call(n: &Node, force: bool) -> Effect {
        let title = &n.title;
        Effect::Call {
            label: format!("归档「{title}」"),
            method: "task.archive",
            params: if force {
                json!({"id": n.id, "stopRuns": true, "force": true})
            } else {
                json!({"id": n.id, "stopRuns": true})
            },
            confirmed: force,
            then: Some(format!("done:已归档「{title}」（侧边栏 h 能恢复）")),
        }
    }

    /// The first ⏎ on archive or delete: what would go, and how to confirm.
    fn arm(cx: &Cx<'_>, n: &Node, item: Item) -> Effect {
        let ids: HashSet<&str> = subtree(cx.data, &n.id)
            .iter()
            .map(|x| x.id.as_str())
            .collect();
        let lives = cx
            .data
            .runs
            .values()
            .filter(|r| live(r) && r.task_id.as_deref().is_some_and(|t| ids.contains(t)))
            .count();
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

    /// The plan-editing keys on the selected node: `s` `o` `E` `+` `d` `M` `b` `t` and Esc (drops a
    /// mark). None when the key is not one of them. The plan tab calls this for its own tree.
    pub fn edit_key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Option<Effect> {
        // A second d (or t) confirms only when nothing else was pressed in between.
        if !matches!(k.code, KeyCode::Char('d' | 't')) {
            self.armed = None;
        }
        let n = cx.sel_node()?.clone();
        Some(match k.code {
            KeyCode::Esc if self.mark.is_some() => {
                self.mark = None;
                Effect::info("已取消标记")
            }
            KeyCode::Char('s') => self.cycle(cx, &n.id, Field::Size),
            KeyCode::Char('o') => self.cycle(cx, &n.id, Field::Model),
            KeyCode::Char('E') => self.cycle(cx, &n.id, Field::Effort),
            KeyCode::Char('+') => Effect::Prompt {
                label: format!("「{}」下加子任务", n.title),
                tag: format!("child:{}", n.id),
                initial: String::new(),
            },
            KeyCode::Char('d') => self.remove(cx, &n),
            KeyCode::Char('M') => self.mark_or_move(cx, &n),
            KeyCode::Char('b') => self.mark_or_block(cx, &n),
            KeyCode::Char('t') if n.phase == "draft" => {
                Effect::error(vec!["草稿还没批准：按 2 到 plan 页，y 按两次批准".into()])
            }
            // A verifier is a run that costs money: a stray `t` only asks.
            KeyCode::Char('t') if self.armed.as_deref() != Some(&format!("verify:{}", n.id)) => {
                self.armed = Some(format!("verify:{}", n.id));
                Effect::info(format!(
                    "再按一次 t 让 verifier 验收「{}」（会起一个 run）",
                    n.title
                ))
            }
            KeyCode::Char('t') => {
                self.armed = None;
                Effect::call(
                    format!("验收「{}」", n.title),
                    "task.verify",
                    json!({"id": n.id}),
                )
            }
            _ => return None,
        })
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

    /// After a field step: the queued press goes next, from what this one wrote.
    fn after_edit(&mut self, cx: &Cx<'_>, shown: Effect) -> Effect {
        self.inflight = false;
        match self.queue.pop_front() {
            Some((id, field)) => Effect::Many(vec![shown, self.cycle(cx, &id, field)]),
            None => shown,
        }
    }

    fn remember(&mut self, v: &Value) {
        let Some(t) = v.get("task") else {
            return;
        };
        let s = |k: &str| t.get(k).and_then(Value::as_str).map(str::to_owned);
        if let (Some(id), Some(version)) = (s("id"), t.get("version").and_then(Value::as_u64)) {
            self.written.insert(
                id,
                Written {
                    version,
                    model: s("model"),
                    effort: s("effort"),
                    size: s("size"),
                },
            );
        }
    }

    fn conflict(&mut self) -> Effect {
        self.written.clear();
        self.queue.clear();
        self.inflight = false;
        Effect::error(vec![
            "这个节点刚被别处改过，已刷新成最新的，再按一次".into(),
        ])
    }

    /// The answer to a call this view made. The plan tab forwards its own here too.
    pub fn answer(&mut self, tag: &str, r: Result<Value, CaptainError>, cx: &Cx<'_>) -> Effect {
        let (kind, rest) = tag.split_once(':').unwrap_or((tag, ""));
        match (kind, r) {
            ("edit", Ok(v)) => {
                self.remember(&v);
                self.after_edit(cx, Effect::info(rest))
            }
            ("save" | "move", Ok(v)) => {
                self.remember(&v);
                Effect::info(rest)
            }
            ("edit" | "save" | "move", Err(e)) if e.body.code == ErrorCode::Conflict => {
                self.conflict()
            }
            ("edit", Err(e)) => self.after_edit(cx, Effect::error(vec![dep_refusal(&e, "改不了")])),
            ("save", Err(e)) => Effect::error(error_lines("保存", &e)),
            ("move", Err(e)) => Effect::error(vec![dep_refusal(&e, "移不了")]),
            ("dep", Ok(_)) => {
                self.mark = None;
                Effect::info(rest)
            }
            ("dep", Err(e)) => Effect::error(vec![dep_refusal(&e, "加不了")]),
            ("preview", Ok(v)) => {
                if self
                    .menu
                    .as_ref()
                    .is_some_and(|m| m.armed == Some(Item::Delete))
                {
                    Effect::error(vec![
                        format!("{}，不能恢复。", delete_summary(&v)),
                        "再按 enter 确认彻底删除，Esc 取消".to_owned(),
                    ])
                } else {
                    Effect::None
                }
            }
            ("delstop", r) => {
                let left = self
                    .stopping
                    .get(rest)
                    .copied()
                    .unwrap_or(1)
                    .saturating_sub(1);
                if left > 0 {
                    self.stopping.insert(rest.to_owned(), left);
                    return Effect::None;
                }
                self.stopping.remove(rest);
                match (r, cx.data.node(rest)) {
                    (Err(e), _) => Effect::error(vec![format!("停不下 run：{}", e.body.message)]),
                    (Ok(_), Some(n)) => Self::delete_now(n),
                    (Ok(_), None) => Effect::None,
                }
            }
            ("rerun", Ok(_)) => Self::rerun_start(rest),
            ("rerunstarted", Ok(_)) => {
                let (_, model) = rest.split_once(':').unwrap_or((rest, ""));
                Effect::info(format!("用 {model} 重跑：好了"))
            }
            // A reopened task is the scheduler's to start too: it may have been first, with the
            // model the task now names.
            ("rerunstarted", Err(e)) if e.body.message.contains("already has a worker running") => {
                let (_, model) = rest.split_once(':').unwrap_or((rest, ""));
                Effect::info(format!("已重新打开，用 {model} 重跑：好了"))
            }
            ("done", Ok(_)) => Effect::info(rest),
            (_, Err(e)) => Effect::error(error_lines("操作", &e)),
            _ => Effect::None,
        }
    }

    /// A prompt this view asked for. The plan tab forwards its own here too.
    pub fn answer_prompt(&mut self, tag: &str, text: &str, cx: &Cx<'_>) -> Effect {
        let text = text.trim().to_owned();
        let mut parts = tag.splitn(3, ':');
        let (kind, a, b) = (
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
            parts.next().unwrap_or(""),
        );
        match kind {
            "child" if !text.is_empty() => Effect::Call {
                label: format!("加子任务「{text}」"),
                method: "task.create",
                params: json!({"title": text, "parentId": a}),
                confirmed: false,
                then: Some(format!("done:已加子任务「{text}」")),
            },
            "rerun" if !text.is_empty() => {
                let Some(n) = cx.data.node(a) else {
                    return Effect::None;
                };
                // A finished task is reopened first (#265): a worker on a ✅ task idled forever,
                // since finished-task cleanup only fires on the change to done. Done again, its
                // worker is stopped as usual. The model goes on the task so the scheduler, which
                // may start the reopened task first, uses it too.
                if matches!(n.intent.as_str(), "done" | "cancelled") {
                    return Effect::Call {
                        label: format!("重新打开「{}」", n.title),
                        method: "task.update",
                        params: json!({"id": n.id, "expectVersion": self.latest(n).version,
                            "patch": {"intent": "todo", "model": text}}),
                        confirmed: false,
                        then: Some(format!("rerun:{a}:{text}")),
                    };
                }
                match live_run(cx.data, n) {
                    Some(r) => Effect::Call {
                        label: "停掉现在的 run".into(),
                        method: "run.stop",
                        params: json!({"id": r.id}),
                        confirmed: true,
                        then: Some(format!("rerun:{a}:{text}")),
                    },
                    None => Self::rerun_start(&format!("{a}:{text}")),
                }
            }
            "title" | "brief" | "acceptance" | "model" => {
                // a = the version the prompt was opened on, b = the node.
                let version = a.parse::<u64>().unwrap_or(0);
                let Some(n) = cx.data.node(b) else {
                    return Effect::None;
                };
                // Clearing the model means "use the default"; an empty title is not allowed.
                if text.is_empty() && kind != "model" {
                    return Effect::None;
                }
                let patch = match kind {
                    "model" if text.is_empty() => json!({"model": null}),
                    "brief" | "acceptance" => json!({kind: from_line(&text)}),
                    _ => json!({kind: text}),
                };
                Self::update(n, version, &patch, "已保存")
            }
            _ => Effect::None,
        }
    }
}

impl View for TreeView {
    fn title(&self) -> &'static str {
        "任务"
    }

    fn disarm(&mut self) {
        self.armed = None;
        if let Some(m) = &mut self.menu {
            m.armed = None;
        }
        self.card.disarm();
        self.asks.disarm();
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
        let rows = self.rows(cx);
        // Rows, plus the title line and the bottom border; at most half, so the detail shows.
        let tree_h = u16::try_from(rows.len() + 2)
            .unwrap_or(u16::MAX)
            .min(area.height / 2)
            .max(area.height.min(4));
        let [tree_r, detail_r] =
            Layout::vertical([Constraint::Length(tree_h), Constraint::Min(0)]).areas(area);
        let title = match &self.mark {
            Some(m) => format!(
                " 树 · 📌 {} ",
                cx.data.node(&m.id).map_or("?", |n| n.title.as_str())
            ),
            None => " 树 ".into(),
        };
        let block = Block::default().borders(Borders::BOTTOM).title(title);
        let inner = block.inner(tree_r);
        f.render_widget(block, tree_r);
        self.hits.clear();
        let pos = rows.iter().position(|(_, n)| n.id == cx.sel).unwrap_or(0);
        let h = inner.height as usize;
        let top = (pos + 1).saturating_sub(h);
        for (i, (depth, n)) in rows.iter().enumerate().skip(top).take(h) {
            let y = inner.y + u16::try_from(i - top).unwrap_or(0);
            self.hits.push((y, n.id.clone()));
            let sel = n.id == cx.sel;
            let line = node_line(cx, n, *depth, sel, self.folded.contains(&n.id), inner.width);
            let style = if sel {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            f.render_widget(
                Paragraph::new(line).style(style),
                Rect::new(inner.x, y, inner.width, 1),
            );
        }
        let card = self.asks.draw_cx(f, detail_r, cx);
        let detail_r = Rect {
            y: detail_r.y + card,
            height: detail_r.height.saturating_sub(card),
            ..detail_r
        };
        if let Some(n) = cx.sel_node() {
            let mut lines = detail_lines(cx.data, n);
            // The review card goes under the title and meta, above the brief it is about.
            if let Some(c) = self.card.view(cx) {
                let at = lines.len().min(2);
                let mut card = vec![
                    Line::raw(""),
                    Line::styled(
                        format!("┌ {}", c.title),
                        Style::default()
                            .fg(Color::Yellow)
                            .add_modifier(Modifier::BOLD),
                    ),
                ];
                let w = usize::from(detail_r.width);
                card.extend(
                    c.lines
                        .into_iter()
                        .flat_map(|l| wrap_line(&Line::raw(format!("│ {l}")), w, 2, "│ ")),
                );
                card.push(Line::styled(
                    format!("└ {}", c.keys),
                    Style::default().fg(Color::Yellow),
                ));
                lines.splice(at..at, card);
            }
            let lines = wrap_lines(&lines, usize::from(detail_r.width));
            f.render_widget(Paragraph::new(lines), detail_r);
        }
        if let Some(menu) = &mut self.menu {
            // Items follow the node as it changes (a run starts, a task is marked done) while
            // the menu is open, so what is offered is what can be done now.
            if let Some(n) = cx.data.node(&menu.task) {
                let items = Self::items(cx.data, n);
                if items != menu.items {
                    let cur = menu.items.get(menu.sel).copied();
                    menu.sel = cur
                        .and_then(|c| items.iter().position(|i| *i == c))
                        .unwrap_or(0);
                    menu.items = items;
                    menu.armed = None;
                }
            }
            let at = self
                .hits
                .iter()
                .find(|(_, id)| *id == menu.task)
                .map_or(area.y, |(y, _)| *y + 1);
            draw_menu(f, menu, area, at);
        }
    }

    fn key(&mut self, k: &KeyEvent, cx: &Cx<'_>) -> Effect {
        if self.menu.is_some() {
            return self.menu_key(k, cx);
        }
        if let Some(e) = self.card.key(k, cx) {
            return e;
        }
        if let Some(e) = self.asks.key_cx(k, cx) {
            return e;
        }
        self.node_key(k, cx)
    }

    fn hints(&self, cx: &Cx<'_>) -> Vec<String> {
        if self.menu.is_some() {
            return vec!["↑↓ 选".into(), "⏎ 执行".into(), "Esc 关".into()];
        }
        let mut out: Vec<String> = Vec::new();
        // First, so a narrow page does not cut it off (#248).
        if cx.sel_node().is_some_and(|n| n.phase == "draft") {
            out.push("2 计划页 y×2 批准".into());
        }
        out.extend(
            [
                "↑↓ 选",
                "m 操作",
                "⏎ agent",
                "+ 子任务",
                "s/o/E 大小/模型/effort",
                "M 移动",
                "b 依赖",
                "d d 删",
                "i 发消息",
                "] 下一件",
                "} 下一棵树",
            ]
            .map(String::from),
        );
        if cx.sel_node().is_some_and(|n| n.phase != "draft") {
            out.push("t 验收".into());
        }
        out
    }

    fn mouse(&mut self, m: Mouse, _x: u16, y: u16, cx: &Cx<'_>) -> Effect {
        if let Some(menu) = &mut self.menu {
            let hit = menu.hits.iter().find(|(row, _)| *row == y).map(|(_, i)| *i);
            return match (m, hit) {
                (Mouse::Click | Mouse::Double, Some(i)) => {
                    if menu.sel != i {
                        menu.sel = i;
                        menu.armed = None;
                    }
                    self.choose(cx)
                }
                (Mouse::Click | Mouse::Right, None) => {
                    self.menu = None;
                    Effect::None
                }
                _ => Effect::None,
            };
        }
        let hit = self
            .hits
            .iter()
            .find(|(row, _)| *row == y)
            .map(|(_, id)| id.clone());
        match (m, hit) {
            (Mouse::Click, Some(id)) => Effect::Select(id),
            (Mouse::Double, Some(id)) => Effect::Many(vec![Effect::Select(id), Effect::FocusAgent]),
            (Mouse::Right, Some(id)) => {
                self.open_menu(cx.data, &id);
                Effect::Select(id)
            }
            (Mouse::WheelDown, _) => self.step(cx, 1),
            (Mouse::WheelUp, _) => self.step(cx, -1),
            _ => Effect::None,
        }
    }

    fn changed(&mut self, cx: &Cx<'_>) -> Effect {
        self.card.changed(cx)
    }

    fn reply(&mut self, tag: &str, r: Result<Value, CaptainError>, cx: &Cx<'_>) -> Effect {
        if let Some(e) = self.card.reply(tag, r.clone()) {
            return e;
        }
        self.answer(tag, r, cx)
    }

    fn typing(&self) -> bool {
        self.asks.typing()
    }

    fn prompted(&mut self, tag: &str, text: String, cx: &Cx<'_>) -> Effect {
        if let Some(e) = self.card.prompted(tag, &text) {
            return e;
        }
        self.answer_prompt(tag, &text, cx)
    }
}

/// The node, whole: title (never cut here), meta, schedule, dependencies, evidence, run, cost,
/// brief and acceptance.
fn detail_lines(d: &Data, n: &Node) -> Vec<Line<'static>> {
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let head = Style::default()
        .fg(Color::Cyan)
        .add_modifier(Modifier::BOLD);
    let mut out = vec![Line::styled(format!("{} {}", icon_of(d, n), n.title), bold)];
    let meta = meta_of(d, n);
    if !meta.is_empty() {
        out.push(Line::styled(meta, dim()));
    }
    if n.parent_id.is_some()
        && let Some(w) = n.wave
    {
        let crit = if n.on_critical_path { " · 关键" } else { "" };
        out.push(Line::styled(
            format!("批次 {}{crit}", w + 1),
            if n.on_critical_path {
                Style::default().fg(Color::Red)
            } else {
                dim()
            },
        ));
    }
    let title_of = |id: &str| d.node(id).map_or("?".to_owned(), |x| x.title.clone());
    let waits: Vec<String> = d
        .deps
        .iter()
        .filter(|x| x.blocked_id == n.id)
        .map(|x| title_of(&x.blocker_id))
        .collect();
    let holds: Vec<String> = d
        .deps
        .iter()
        .filter(|x| x.blocker_id == n.id)
        .map(|x| title_of(&x.blocked_id))
        .collect();
    if !waits.is_empty() {
        out.push(Line::styled(format!("⇠ 等 {}", waits.join("、")), dim()));
    }
    if !holds.is_empty() {
        out.push(Line::styled(
            format!("⇢ {} 在等它", holds.join("、")),
            dim(),
        ));
    }
    // 证据: while a check runs the old verdict is hidden, so it is never read as the new one.
    let accent = Style::default().fg(Color::Yellow);
    if is_verifying(d, n) {
        out.push(Line::styled("证据 🔍 检查中…（verifier 在验收）", accent));
    } else if is_plan_checking(d, n) {
        out.push(Line::styled(
            "🔍 计划检查中：意见会作为评论出现在各节点上",
            accent,
        ));
    } else if let Some(v) = verdict_text(n) {
        let bad = n.verdict.as_ref().is_some_and(|x| x.result != "pass");
        out.push(Line::from(vec![
            Span::styled(
                format!("证据 {v}"),
                Style::default().fg(if bad { Color::Red } else { Color::Green }),
            ),
            Span::styled("  t 重验", dim()),
        ]));
    }
    if let Some(r) = d.run_of(n) {
        let state = if live(r) {
            r.state.as_str()
        } else {
            "已结束"
        };
        // Taken over = keys go to its terminal from the pane below, not to Captain (#250).
        let in_term = if r.taken_over && live(r) {
            " · 你在它的终端里"
        } else {
            ""
        };
        out.push(Line::styled(
            format!("run {} · {} · {state}{in_term}", r.role, r.model),
            dim(),
        ));
    }
    if let Some(c) = cost_line(n) {
        out.push(Line::styled(c, dim()));
    }
    let options = d.children(&n.id).filter(|x| x.is_option).count();
    if n.phase == "draft" && options > 0 {
        out.push(Line::raw(""));
        out.push(Line::styled(format!("{options} 个拆法待选"), head));
        out.push(Line::raw("选中一个 🔀 方案，按 p 两次用它，其余方案归档。"));
    }
    if !n.brief.trim().is_empty() {
        out.push(Line::raw(""));
        out.push(Line::styled("brief", head));
        out.extend(n.brief.lines().map(|l| Line::raw(l.to_owned())));
    }
    if !n.acceptance.trim().is_empty() {
        out.push(Line::raw(""));
        out.push(Line::styled("完成条件", head));
        out.extend(n.acceptance.lines().map(|l| Line::raw(l.to_owned())));
    }
    out
}

/// `PASS 2/2 · 草稿 · worker · sonnet · high · 大小 M · 1/3 · $0.25 · 仓库 x`.
fn meta_of(d: &Data, n: &Node) -> String {
    if n.is_option {
        return format!("方案 · {}", n.brief.lines().next().unwrap_or(""));
    }
    let mut parts: Vec<String> = Vec::new();
    if is_verifying(d, n) {
        parts.push("验证中…".into());
    } else if is_plan_checking(d, n) {
        parts.push("计划检查中…".into());
    } else if let Some(v) = verdict_text(n) {
        parts.push(v);
    }
    if n.phase == "draft" {
        parts.push("草稿".into());
    }
    // With a run, its own model stands in for the planned one.
    match d.run_of(n) {
        Some(r) => {
            parts.push(if is_plan_check(r) {
                "计划检查".into()
            } else {
                r.role.clone()
            });
            parts.push(r.model.clone());
        }
        None => parts.extend(n.model.clone()),
    }
    parts.extend(n.effort.clone());
    if let Some(s) = &n.size {
        parts.push(format!("大小 {s}"));
    }
    if n.badges.total > 0 {
        parts.push(format!("{}/{}", n.badges.done, n.badges.total));
    }
    if n.badges.cost_usd > 0.0 {
        parts.push(usd(n.badges.cost_usd, n.badges.cost_is_estimate));
    }
    // Where a tree works, on its top-level task only: subtasks share it.
    if n.parent_id.is_none() {
        if n.no_repo {
            parts.push("无仓库".into());
        } else if let Some(r) = &n.repo {
            parts.push(format!("仓库 {}", r.rsplit('/').next().unwrap_or(r)));
        }
    }
    parts.join(" · ")
}

fn draw_menu(f: &mut Frame<'_>, menu: &mut Menu, within: Rect, at: u16) {
    let width = menu
        .items
        .iter()
        .map(|a| a.label().width() + 4)
        .max()
        .unwrap_or(10)
        .min(within.width as usize);
    let height = u16::try_from(menu.items.len() + 2)
        .unwrap_or(within.height)
        .min(within.height);
    let top = at.min(within.bottom().saturating_sub(height)).max(within.y);
    let r = Rect::new(
        within.x + 2.min(within.width.saturating_sub(1)),
        top,
        u16::try_from(width)
            .unwrap_or(within.width)
            .min(within.width.saturating_sub(2)),
        height,
    );
    menu.hits.clear();
    let mut lines: Vec<Line<'_>> = Vec::new();
    for (i, a) in menu.items.iter().enumerate() {
        menu.hits.push((r.y + 1 + u16::try_from(i).unwrap_or(0), i));
        let style = if i == menu.sel {
            Style::default().add_modifier(Modifier::REVERSED)
        } else if matches!(a, Item::Delete) {
            Style::default().fg(Color::Red)
        } else {
            Style::default()
        };
        lines.push(Line::styled(format!(" {} ", a.label()), style));
    }
    f.render_widget(Clear, r);
    f.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" 操作 ")),
        r,
    );
}

/// `▸ - 🔄 Title ……… 1/3`, cut to `w` cells with the count kept.
fn node_line(
    cx: &Cx<'_>,
    n: &Node,
    depth: usize,
    sel: bool,
    folded: bool,
    w: u16,
) -> Line<'static> {
    let fold = if cx.data.children(&n.id).next().is_none() {
        " "
    } else if folded {
        "+"
    } else {
        "-"
    };
    let checking = (is_verifying(cx.data, n) || is_plan_checking(cx.data, n))
        && !cx.data.asks().any(|a| a.task_id.as_deref() == Some(&n.id));
    let icon = if checking {
        "🔍"
    } else {
        icon_of(cx.data, n)
    };
    let lead = format!(
        "{}{}{fold}{icon} ",
        if sel { "▸" } else { " " },
        "  ".repeat(depth),
    );
    let right = if n.badges.total > 0 {
        format!(" {}/{}", n.badges.done, n.badges.total)
    } else {
        String::new()
    };
    let room = (w as usize).saturating_sub(lead.width() + right.width());
    let title = fit(&n.title, room);
    let pad = room.saturating_sub(title.width());
    Line::from(vec![
        Span::raw(lead),
        Span::raw(title),
        Span::raw(" ".repeat(pad)),
        Span::styled(right, dim()),
    ])
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::super::testing::{code, key, screen};
    use super::super::{Out, Page, tests::data};
    use super::*;
    use crate::panel::model::{Dep, Verdict};

    fn page() -> Page {
        Page::new("t_1".into())
    }

    fn calls(out: &[Out]) -> Vec<(&'static str, Value)> {
        out.iter()
            .filter_map(|o| match o {
                Out::Call { method, params, .. } => Some((*method, params.clone())),
                _ => None,
            })
            .collect()
    }

    fn reply_tag(out: &[Out]) -> String {
        out.iter()
            .find_map(|o| match o {
                Out::Call {
                    reply: Some((_, t)),
                    ..
                } => Some(t.clone()),
                _ => None,
            })
            .unwrap_or_default()
    }

    fn row_of(s: &str, text: &str) -> u16 {
        let Some(y) = s.lines().position(|l| l.contains(text)) else {
            panic!("no {text}: {s}")
        };
        u16::try_from(y).unwrap_or(0)
    }

    #[test]
    fn i_opens_a_message_line_for_the_selected_node() {
        let d = data();
        let mut p = page();
        screen(60, 30, |f| p.draw(f, &d));
        p.key(&key('i'), &d);
        for c in "先导入".chars() {
            p.key(&key(c), &d);
        }
        let s = screen(60, 30, |f| p.draw(f, &d));
        assert!(s.contains("先导入"), "{s}");
    }

    #[test]
    fn tree_lists_the_root_and_children_and_moves() {
        let d = data();
        let mut p = page();
        let out = screen(40, 12, |f| p.draw(f, &d));
        assert!(out.contains("上线个人博客"), "{out}");
        assert!(out.contains("写文章"), "{out}");
        assert!(!out.contains("别的任务"), "{out}");
        assert!(out.contains("m 操作"), "{out}");
        p.key(&key('j'), &d);
        assert_eq!(p.sel(&d), "t_2");
        p.key(&code(KeyCode::Down), &d);
        assert_eq!(p.sel(&d), "t_3");
        p.key(&code(KeyCode::Left), &d);
        assert_eq!(p.sel(&d), "t_1");
        p.key(&code(KeyCode::Left), &d);
        assert!(!screen(40, 12, |f| p.draw(f, &d)).contains("写文章"));
    }

    #[test]
    fn click_selects_double_click_goes_to_the_agent_right_click_opens_the_menu() {
        let d = data();
        let mut p = page();
        let s = screen(60, 30, |f| p.draw(f, &d));
        let y = row_of(&s, "配域名");
        p.mouse(Mouse::Click, 5, y, &d);
        assert_eq!(p.sel(&d), "t_3");
        assert_eq!(p.mouse(Mouse::Double, 5, y, &d), vec![Out::FocusAgent]);
        p.mouse(Mouse::Right, 5, y, &d);
        let s = screen(60, 30, |f| p.draw(f, &d));
        assert!(s.contains("启动 run"), "{s}");
        let o = p.mouse(Mouse::Click, 8, row_of(&s, "标为完成"), &d);
        assert_eq!(calls(&o)[0].0, "task.update");
        assert_eq!(calls(&o)[0].1["patch"]["intent"], "done");
        assert_eq!(calls(&o)[0].1["id"], "t_3");
    }

    #[test]
    fn size_presses_queue_and_step_from_what_was_written() {
        let d = data();
        let mut p = page();
        let o = p.key(&key('s'), &d);
        assert_eq!(calls(&o)[0].1["patch"]["size"], "S");
        assert_eq!(calls(&o)[0].1["expectVersion"], 2);
        // The second press waits for the first.
        assert!(p.key(&key('s'), &d).is_empty());
        let o = p.reply(
            0,
            &reply_tag(&o),
            Ok(json!({"task": {"id": "t_1", "version": 3, "size": "S"}})),
            &d,
        );
        assert_eq!(calls(&o)[0].1["patch"]["size"], "M");
        assert_eq!(calls(&o)[0].1["expectVersion"], 3);
        assert!(screen(60, 20, |f| p.draw(f, &d)).contains("大小 → S"));
    }

    #[test]
    fn a_conflict_says_reload_and_retry() {
        let d = data();
        let mut p = page();
        let o = p.key(&key('o'), &d);
        assert_eq!(calls(&o)[0].1["patch"]["model"], "haiku");
        let e = CaptainError::new(ErrorCode::Conflict, "version");
        p.reply(0, &reply_tag(&o), Err(e), &d);
        assert!(screen(60, 20, |f| p.draw(f, &d)).contains("刚被别处改过"));
        // Not stuck in flight: the next press goes out.
        assert_eq!(calls(&p.key(&key('o'), &d)).len(), 1);
    }

    #[test]
    fn move_refuses_under_itself_then_moves() {
        let mut d = data();
        d.nodes.insert(
            2,
            Node {
                id: "t_4".into(),
                title: "写文章一".into(),
                parent_id: Some("t_2".into()),
                ..Node::default()
            },
        );
        let mut p = page();
        p.key(&key('j'), &d); // 写文章
        p.key(&key('M'), &d);
        p.key(&key('j'), &d); // 写文章一
        p.key(&key('M'), &d);
        assert!(screen(60, 20, |f| p.draw(f, &d)).contains("不能把「写文章」移到它自己下面"));
        p.key(&code(KeyCode::Esc), &d);
        p.key(&key('j'), &d); // 配域名
        let o = p.key(&key('M'), &d);
        assert_eq!(calls(&o)[0].0, "task.move");
        assert_eq!(calls(&o)[0].1["newParentId"], "t_3");
    }

    #[test]
    fn dependency_marks_adds_and_removes_and_shows() {
        let mut d = data();
        let mut p = page();
        p.key(&key('j'), &d);
        p.key(&key('b'), &d);
        assert!(screen(60, 20, |f| p.draw(f, &d)).contains("📌 写文章"));
        p.key(&key('j'), &d);
        let o = p.key(&key('b'), &d);
        assert_eq!(calls(&o)[0].0, "task.addDep");
        let e = CaptainError::new(ErrorCode::Validation, "would deadlock the tree");
        p.reply(0, &reply_tag(&o), Err(e), &d);
        let s = screen(60, 20, |f| p.draw(f, &d));
        assert!(s.contains("加不了：会卡死"), "{s}");
        assert!(s.contains("📌 写文章"), "mark stays: {s}");
        p.key(&code(KeyCode::Esc), &d); // notice
        p.key(&code(KeyCode::Esc), &d); // mark
        assert!(!screen(60, 20, |f| p.draw(f, &d)).contains("📌"));
        d.deps.push(Dep {
            blocker_id: "t_2".into(),
            blocked_id: "t_3".into(),
        });
        assert!(screen(60, 20, |f| p.draw(f, &d)).contains("⇠ 等 写文章"));
        p.key(&key('k'), &d);
        p.key(&key('b'), &d);
        p.key(&key('j'), &d);
        assert_eq!(calls(&p.key(&key('b'), &d))[0].0, "task.removeDep");
    }

    #[test]
    fn d_twice_deletes_a_draft_and_archives_what_was_approved() {
        let mut d = data();
        for n in &mut d.nodes {
            n.phase = "draft".into();
        }
        let mut p = page();
        p.key(&key('j'), &d);
        assert!(p.key(&key('d'), &d).is_empty());
        assert!(screen(60, 20, |f| p.draw(f, &d)).contains("再按一次 d 删掉「写文章」"));
        assert_eq!(calls(&p.key(&key('d'), &d))[0].0, "task.delete");
        d.nodes[1].phase = "approved".into();
        p.key(&key('d'), &d);
        // Anything else in between disarms it.
        p.key(&key('x'), &d);
        assert!(p.key(&key('d'), &d).is_empty());
        assert_eq!(calls(&p.key(&key('d'), &d))[0].0, "task.archive");
    }

    #[test]
    fn menu_hides_runs_on_a_draft_and_delete_asks_twice() {
        let mut d = data();
        d.nodes[0].phase = "draft".into();
        let mut p = page();
        p.key(&key('m'), &d);
        let s = screen(60, 30, |f| p.draw(f, &d));
        assert!(!s.contains("启动 run"), "{s}");
        assert!(!s.contains("验收（跑 verifier）"), "{s}");
        assert!(s.contains("加子任务…"), "{s}");
        for _ in 0..20 {
            p.key(&code(KeyCode::Down), &d);
        }
        let o = p.key(&code(KeyCode::Enter), &d);
        assert!(matches!(
            &o[..],
            [Out::Call {
                dry_run: true,
                method: "task.delete",
                ..
            }]
        ));
        assert!(screen(60, 30, |f| p.draw(f, &d)).contains("再按 enter 确认彻底删除"));
        let o = p.key(&code(KeyCode::Enter), &d);
        assert!(matches!(
            &o[..],
            [Out::Call {
                dry_run: false,
                confirmed: true,
                method: "task.delete",
                ..
            }]
        ));
    }

    #[test]
    fn brief_keeps_line_breaks_through_the_prompt() {
        let d = data();
        let mut p = page();
        p.key(&key('m'), &d);
        let s = screen(60, 30, |f| p.draw(f, &d));
        let first = row_of(&s, "启动 run");
        for _ in first..row_of(&s, "改 brief…") {
            p.key(&code(KeyCode::Down), &d);
        }
        p.key(&code(KeyCode::Enter), &d);
        for c in "line one".chars() {
            p.key(&key(c), &d);
        }
        p.key(
            &KeyEvent::new(KeyCode::Enter, crossterm::event::KeyModifiers::ALT),
            &d,
        );
        for c in "line two".chars() {
            p.key(&key(c), &d);
        }
        let o = p.key(&code(KeyCode::Enter), &d);
        assert_eq!(calls(&o)[0].1["patch"]["brief"], "line one\nline two");
        assert_eq!(calls(&o)[0].1["expectVersion"], 2);
    }

    #[test]
    fn delete_with_a_live_run_stops_it_first() {
        let mut d = data();
        d.nodes[1].current_run_id = Some("r_1".into());
        d.runs.insert(
            "r_1".into(),
            Run {
                id: "r_1".into(),
                task_id: Some("t_2".into()),
                state: "running".into(),
                ..Run::default()
            },
        );
        let mut p = page();
        p.key(&key('j'), &d);
        p.key(&key('m'), &d);
        for _ in 0..20 {
            p.key(&code(KeyCode::Down), &d);
        }
        p.key(&code(KeyCode::Enter), &d);
        assert!(screen(60, 30, |f| p.draw(f, &d)).contains("先停掉 1 个 run"));
        let o = p.key(&code(KeyCode::Enter), &d);
        assert_eq!(calls(&o)[0].0, "run.stop");
        let o = p.reply(0, &reply_tag(&o), Ok(json!({})), &d);
        assert_eq!(calls(&o)[0].0, "task.delete");
    }

    #[test]
    fn detail_shows_meta_verdict_cost_brief_and_a_running_check() {
        let mut d = data();
        let n = &mut d.nodes[0];
        n.brief = "do it".into();
        n.acceptance = "it works".into();
        n.size = Some("M".into());
        n.model = Some("haiku".into());
        n.effort = Some("low".into());
        n.verdict = Some(Verdict {
            stage: "verifier".into(),
            result: "pass".into(),
            passed: Some(2),
            total: Some(2),
        });
        n.badges.cost_usd = 0.25;
        n.badges.own_cost_usd = 0.05;
        let mut p = page();
        let s = screen(80, 30, |f| p.draw(f, &d));
        assert!(s.contains("证据 PASS 2/2"), "{s}");
        assert!(s.contains("haiku · low · 大小 M"), "{s}");
        assert!(
            s.contains("花费 $0.25（本节点 $0.050，其余是子任务）"),
            "{s}"
        );
        assert!(s.contains("完成条件"), "{s}");
        d.runs.insert(
            "r_v".into(),
            Run {
                id: "r_v".into(),
                task_id: Some("t_1".into()),
                role: "verifier".into(),
                state: "running".into(),
                ..Run::default()
            },
        );
        let s = screen(80, 30, |f| p.draw(f, &d));
        assert!(s.contains("🔍 检查中…"), "{s}");
        assert!(!s.contains("PASS 2/2"), "old verdict hidden: {s}");
    }

    fn with_run(state: &str) -> Data {
        let mut d = data();
        d.nodes[1].current_run_id = Some("r_1".into());
        d.runs.insert(
            "r_1".into(),
            Run {
                id: "r_1".into(),
                task_id: Some("t_2".into()),
                state: state.into(),
                model: "opus".into(),
                ..Run::default()
            },
        );
        d
    }

    /// m on 写文章, then Down to the item whose label contains `label`.
    fn menu_on(p: &mut Page, d: &Data, label: &str) {
        p.key(&key('j'), d);
        p.key(&key('m'), d);
        let s = screen(60, 30, |f| p.draw(f, d));
        let first = row_of(&s, "┐").saturating_add(1);
        for _ in first..row_of(&s, label) {
            p.key(&code(KeyCode::Down), d);
        }
    }

    #[test]
    fn rerun_does_not_offer_to_stop_an_interrupted_run() {
        for (state, stops) in [("working", true), ("interrupted", false), ("exited", false)] {
            let d = with_run(state);
            let mut p = page();
            menu_on(&mut p, &d, "换模型重跑…");
            p.key(&code(KeyCode::Enter), &d);
            let s = screen(60, 30, |f| p.draw(f, &d));
            assert!(s.contains("用这个模型重跑"), "{state}: {s}");
            assert_eq!(s.contains("停掉现在的 run"), stops, "{state}: {s}");
            let o = p.key(&code(KeyCode::Enter), &d);
            let want = if stops { "run.stop" } else { "run.start" };
            assert_eq!(calls(&o)[0].0, want, "{state}");
        }
    }

    #[test]
    fn rerun_on_a_done_task_reopens_it_first() {
        let mut d = with_run("exited");
        d.nodes[1].intent = "done".into();
        let mut p = page();
        menu_on(&mut p, &d, "换模型重跑…");
        p.key(&code(KeyCode::Enter), &d);
        let s = screen(60, 30, |f| p.draw(f, &d));
        assert!(s.contains("重新打开，用这个模型重跑"), "{s}");
        let o = p.key(&code(KeyCode::Enter), &d);
        let c = calls(&o);
        assert_eq!(c[0].0, "task.update");
        assert_eq!(c[0].1["patch"], json!({"intent": "todo", "model": "opus"}));
        assert_eq!(reply_tag(&o), "rerun:t_2:opus");
    }

    #[test]
    fn stopping_and_cancelling_from_the_menu_ask_twice() {
        let d = with_run("working");
        for (label, method) in [("停止 run", "run.stop"), ("取消任务", "task.update")] {
            let mut p = page();
            menu_on(&mut p, &d, label);
            let o = p.key(&code(KeyCode::Enter), &d);
            assert!(calls(&o).is_empty(), "{label}");
            let s = screen(60, 30, |f| p.draw(f, &d));
            assert!(s.contains("再按 enter"), "{label}: {s}");
            let o = p.key(&code(KeyCode::Enter), &d);
            assert_eq!(calls(&o)[0].0, method, "{label}");
        }
    }

    #[test]
    fn stray_typing_on_the_page_starts_and_stops_nothing() {
        let d = with_run("working");
        let mut p = page();
        p.key(&key('j'), &d);
        // Text meant for the agent: a space no longer opens the menu, a stray letter closes it,
        // and t only asks.
        let mut out = Vec::new();
        for c in "make it so then test ".chars() {
            out.extend(p.key(&key(c), &d));
        }
        out.extend(p.key(&code(KeyCode::Enter), &d));
        let methods: Vec<&str> = calls(&out).iter().map(|c| c.0).collect();
        assert!(
            methods.iter().all(|m| !matches!(
                *m,
                "run.stop" | "run.start" | "task.verify" | "task.delete" | "task.archive"
            )),
            "{methods:?}"
        );
        assert!(!screen(60, 30, |f| p.draw(f, &d)).contains("停止 run"));
    }

    #[test]
    fn t_twice_starts_the_verifier() {
        let d = data();
        let mut p = page();
        p.key(&key('j'), &d);
        assert!(calls(&p.key(&key('t'), &d)).is_empty());
        assert!(screen(60, 30, |f| p.draw(f, &d)).contains("再按一次 t"));
        assert_eq!(calls(&p.key(&key('t'), &d))[0].0, "task.verify");
    }

    #[test]
    fn small_helpers() {
        assert_eq!(next_in(&SIZES, None), Some("S"));
        assert_eq!(next_in(&SIZES, Some("L")), None);
        assert_eq!(next_in(&MODELS, Some("claude-x")), Some("haiku"));
        assert_eq!(from_line(&to_line("a\nb")), "a\nb");
        assert_eq!(usd(0.25, false), "$0.25");
        assert_eq!(usd(0.012, true), "~$0.012");
    }
}
