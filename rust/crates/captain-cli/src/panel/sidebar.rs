//! `capi panel sidebar`: the narrow left panel of Home (V2-RUST §4): top-level tasks with progress,
//! their trees on demand, 🙋 what waits on the person, and actions on a whole task right there
//! (Luke 12/18: done, archive, delete from the list). Keys stay on screen (§9 #7); errors show in
//! full, issue by issue, instead of one cut-off red line (§9 #10).

use std::collections::HashSet;
use std::sync::mpsc::Receiver;
use std::time::Instant;

use captain_client::CallOptions;
use captain_protocol::{CaptainError, ErrorCode};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use super::buttons::Bar;
use super::model::{Data, Node, icon_of};
use std::fmt::Write as _;

mod buttons;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Open,
    Done,
    Reopen,
    StopRun,
    Archive,
    Delete,
    ArchiveForce,
}

impl Action {
    const fn label(&self) -> &'static str {
        match self {
            Self::Open => "打开",
            Self::Done => "标记完成",
            Self::Reopen => "重新打开",
            Self::StopRun => "停止 agent",
            Self::Archive => "归档（整棵，可恢复）",
            Self::Delete => "删除（整棵，不可恢复）",
            Self::ArchiveForce => "归档，丢弃没提交的改动",
        }
    }
}

#[derive(Debug, Clone)]
struct Menu {
    task: String,
    items: Vec<Action>,
    sel: usize,
    /// Delete asks twice: the first press arms it.
    armed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub lines: Vec<String>,
    pub error: bool,
}

/// What the panel asks its host to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    None,
    /// Send this call; the label names it in the notice that reports the outcome.
    Call {
        label: String,
        method: &'static str,
        params: Value,
        confirmed: bool,
    },
    /// Show the task's window (the mux does it; without one, the tree expands here).
    OpenTask(String),
    /// Show the ask's task on its window's 任务 tab with the task selected, where its card is,
    /// whatever tab that window was left on (Luke 12/20: an ask opened on 试验).
    OpenAsk(String),
    /// Open the new-main-task form in a window of its own (what `^b c` does).
    NewTask,
    /// Answer this ask here: it belongs to no task, so no window has it.
    Answer(String),
    Quit,
}

#[derive(Debug, Default)]
pub struct Sidebar {
    sel: Option<String>,
    expanded: HashSet<String>,
    /// Trees folded by hand while current: the current main task stays folded once folded.
    folded: HashSet<String>,
    menu: Option<Menu>,
    pub notice: Option<Notice>,
    /// Row y → task id, from the last draw (mouse hits).
    hits: Vec<(u16, String)>,
    /// The 🙋 等你 row selected (an ask id): ↓ past the last task goes into that list (#263).
    ask_sel: Option<String>,
    /// Row y → ask id, from the last draw.
    ask_hits: Vec<(u16, String)>,
    /// The last left click: row, time, and whether it folded or unfolded a tree.
    last_click: Option<(u16, Instant, bool)>,
    watch: Watch,
    /// The button rows of the last draw.
    bars: [Bar; 2],
    /// The menu's top border row, from the last draw.
    menu_y: u16,
}

/// What the person has already been told about: new asks and finished main tasks ring the
/// terminal once (BEL + OSC 9 desktop notification), and a finished task shows 🔵 until selected.
#[derive(Debug, Default)]
struct Watch {
    seeded: bool,
    asks: HashSet<String>,
    done: HashSet<String>,
    unseen: HashSet<String>,
}

impl Watch {
    /// Messages for what is new since the last update; the first load only takes stock.
    fn update(&mut self, d: &Data) -> Vec<String> {
        if !d.loaded {
            return Vec::new();
        }
        let mut out = Vec::new();
        for a in d.asks() {
            if self.asks.insert(a.id.clone()) && self.seeded {
                let title = a
                    .task_id
                    .as_deref()
                    .and_then(|t| d.node(t))
                    .map_or("Captain", |n| n.title.as_str());
                out.push(format!("🙋 {title} 等你"));
            }
        }
        for n in d.top_level() {
            let done = n.display_state == "done";
            if done && self.done.insert(n.id.clone()) && self.seeded {
                out.push(format!("✅ {} 完成", n.title));
                self.unseen.insert(n.id.clone());
            } else if !done && self.done.remove(&n.id) {
                self.unseen.remove(&n.id);
            }
        }
        self.seeded = true;
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key {
    Up,
    Down,
    Left,
    Right,
    Enter,
    Esc,
    Menu,
    Char(char),
    Quit,
}

/// Visible task rows, depth-first: top-level tasks and the children of expanded ones.
fn rows<'a>(d: &'a Data, expanded: &HashSet<String>) -> Vec<(usize, &'a Node)> {
    fn walk<'a>(
        d: &'a Data,
        n: &'a Node,
        depth: usize,
        expanded: &HashSet<String>,
        out: &mut Vec<(usize, &'a Node)>,
    ) {
        out.push((depth, n));
        if expanded.contains(&n.id) {
            for c in d.children(&n.id) {
                walk(d, c, depth + 1, expanded, out);
            }
        }
    }
    let mut out = Vec::new();
    for n in d.top_level() {
        walk(d, n, 0, expanded, &mut out);
    }
    out
}

/// Marks a notice about the lost daemon: it goes away by itself once the panel is connected again.
pub const OFFLINE: &str = "没连上 captaind";

/// A notice that only said the daemon was gone is stale once the panel is connected again (#264).
#[must_use]
pub fn stale_offline(n: Option<&Notice>, d: &Data) -> bool {
    d.connected && n.is_some_and(|n| n.lines.iter().any(|l| l.contains(OFFLINE)))
}

/// Error text, whole: message, hint, then each failing field on its own line.
#[must_use]
pub fn error_lines(label: &str, e: &CaptainError) -> Vec<String> {
    if e.body.code == ErrorCode::DaemonUnavailable {
        // The client's own English ("not connected to captaind") is not for the person (#264).
        return vec![format!(
            "{label}失败：{OFFLINE}。页面上是断开前的数据，连上后会自动刷新。"
        )];
    }
    if let Some(dirty) = e
        .body
        .data
        .as_ref()
        .and_then(|d| d.get("dirtyWorktrees"))
        .and_then(Value::as_array)
        .filter(|d| !d.is_empty())
    {
        return dirty_lines(label, dirty);
    }
    let mut lines = vec![format!("{label}失败：{}", e.body.message)];
    if let Some(h) = &e.body.hint {
        lines.push(format!("提示：{h}"));
    }
    let data = e.body.data.as_ref();
    let issues = data
        .and_then(|d| d.get("issues").or_else(|| d.get("missing")))
        .and_then(Value::as_array);
    for i in issues.into_iter().flatten() {
        let text = match i {
            Value::String(s) => s.clone(),
            Value::Object(_) => {
                let path = i
                    .get("path")
                    .or_else(|| i.get("title"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let msg = i
                    .get("message")
                    .or_else(|| i.get("missing"))
                    .map(|m| m.as_str().map_or_else(|| m.to_string(), str::to_owned))
                    .unwrap_or_default();
                if path.is_empty() {
                    msg
                } else {
                    format!("{path}：{msg}")
                }
            }
            v => v.to_string(),
        };
        lines.push(format!("· {text}"));
    }
    lines
}

/// Archive or delete refused for uncommitted work (§5.9): say it in the person's words, what would
/// be lost, and the TUI's way forward (the CLI's "pass --force" means nothing here, #253).
fn dirty_lines(label: &str, dirty: &[Value]) -> Vec<String> {
    let mut lines = vec![format!(
        "{label}失败：{} 个工作区有没提交的改动，归档会删掉工作区，这些改动会丢：",
        dirty.len()
    )];
    for d in dirty {
        let path = d.get("path").and_then(Value::as_str).unwrap_or("");
        let files: Vec<&str> = d
            .get("files")
            .and_then(Value::as_array)
            .map(|f| f.iter().filter_map(Value::as_str).collect())
            .unwrap_or_default();
        let shown = files.iter().take(5).copied().collect::<Vec<_>>().join("、");
        let more = if files.len() > 5 {
            format!(" 等 {} 个", files.len())
        } else {
            String::new()
        };
        lines.push(format!("· {shown}{more}（{path}）"));
    }
    lines.push("要留着：先让 agent 提交。不要了：m 菜单选「归档，丢弃没提交的改动」".into());
    lines
}

impl Sidebar {
    /// Desktop notifications for what changed in `d` (the host writes them to the terminal).
    pub fn notifications(&mut self, d: &Data) -> Vec<String> {
        if stale_offline(self.notice.as_ref(), d) {
            self.notice = None;
        }
        self.watch.update(d)
    }

    fn selected<'a>(&self, d: &'a Data) -> Option<&'a Node> {
        let rs = rows(d, &self.open(d));
        self.sel
            .as_ref()
            .and_then(|s| rs.iter().find(|(_, n)| &n.id == s))
            .or_else(|| rs.first())
            .map(|(_, n)| *n)
    }

    fn move_sel(&mut self, d: &Data, delta: isize) {
        let asks: Vec<&str> = d.asks().map(|a| a.id.as_str()).collect();
        if let Some(at) = self
            .ask_sel
            .as_deref()
            .and_then(|s| asks.iter().position(|a| *a == s))
        {
            match at.checked_add_signed(delta) {
                Some(i) if i < asks.len() => self.ask_sel = Some(asks[i].to_owned()),
                Some(_) => {}
                // Up from the first ask: back to the last task.
                None => self.ask_sel = None,
            }
            return;
        }
        self.ask_sel = None;
        let rs = rows(d, &self.open(d));
        let cur = self
            .sel
            .as_ref()
            .and_then(|s| rs.iter().position(|(_, n)| &n.id == s))
            .unwrap_or(0);
        if delta > 0
            && cur + 1 >= rs.len()
            && let Some(first) = asks.first()
        {
            self.ask_sel = Some((*first).to_owned());
            return;
        }
        if rs.is_empty() {
            return;
        }
        let next = cur.saturating_add_signed(delta).min(rs.len() - 1);
        let id = rs[next].1.id.clone();
        self.select(d, id);
    }

    /// The ask row selected, while it is still open.
    fn selected_ask<'a>(&self, d: &'a Data) -> Option<&'a super::model::Ask> {
        let id = self.ask_sel.as_deref()?;
        d.asks().find(|a| a.id == id)
    }

    /// Opens the ask's tree in its window, on the ask's card.
    fn open_ask(a: &super::model::Ask) -> Effect {
        if let Some(t) = &a.task_id {
            return Effect::OpenAsk(t.clone());
        }
        Effect::Answer(a.id.clone())
    }

    fn menu_for(d: &Data, n: &Node) -> Vec<Action> {
        let mut items = vec![Action::Open];
        if n.intent == "done" {
            items.push(Action::Reopen);
        } else {
            items.push(Action::Done);
        }
        if n.current_run_id.as_ref().is_some_and(|r| {
            d.runs
                .get(r)
                .is_none_or(|run| !matches!(run.state.as_str(), "exited" | "killed"))
        }) {
            items.push(Action::StopRun);
        }
        items.push(Action::Archive);
        items.push(Action::ArchiveForce);
        items.push(Action::Delete);
        items
    }

    pub fn key(&mut self, d: &Data, key: &Key) -> Effect {
        if let Some(menu) = &mut self.menu {
            match key {
                Key::Up => menu.sel = menu.sel.saturating_sub(1),
                Key::Down => menu.sel = (menu.sel + 1).min(menu.items.len().saturating_sub(1)),
                Key::Esc | Key::Menu | Key::Left => {
                    // An armed delete's warning goes with the menu (Mac mini 12/19: it stayed).
                    if menu.armed {
                        self.notice = None;
                    }
                    self.menu = None;
                }
                Key::Enter | Key::Right => return self.choose(d),
                Key::Quit => return Effect::Quit,
                Key::Char(_) => {}
            }
            return Effect::None;
        }
        let on_ask = self.selected_ask(d);
        if on_ask.is_none() {
            self.ask_sel = None;
        }
        if let Some(a) = on_ask
            && !matches!(key, Key::Char(']'))
        {
            match key {
                Key::Enter | Key::Right => return Self::open_ask(a),
                Key::Up | Key::Char('k') => self.move_sel(d, -1),
                Key::Down | Key::Char('j') => self.move_sel(d, 1),
                Key::Quit => return Effect::Quit,
                Key::Esc => self.notice = None,
                _ => {}
            }
            return Effect::None;
        }
        match key {
            Key::Up | Key::Char('k') => self.move_sel(d, -1),
            Key::Down | Key::Char('j') => self.move_sel(d, 1),
            Key::Right | Key::Char('l') => {
                if let Some(id) = self.selected(d).map(|n| n.id.clone()) {
                    self.folded.remove(&id);
                    self.expanded.insert(id);
                }
            }
            Key::Left | Key::Char('h') => {
                if let Some(n) = self.selected(d) {
                    let (id, parent) = (n.id.clone(), n.parent_id.clone());
                    if self.open(d).contains(&id) {
                        self.close(&id);
                        return Effect::None;
                    }
                    // On a child: go up to its parent and fold it.
                    if let Some(p) = parent {
                        self.close(&p);
                        self.sel = Some(p);
                    }
                }
            }
            Key::Enter => {
                if let Some(n) = self.selected(d) {
                    return Effect::OpenTask(n.id.clone());
                }
            }
            Key::Menu | Key::Char('m' | ' ') => {
                if let Some(n) = self.selected(d) {
                    self.menu = Some(Menu {
                        task: n.id.clone(),
                        items: Self::menu_for(d, n),
                        sel: 0,
                        armed: false,
                    });
                }
            }
            // The first thing waiting on the person, in its tree's window (Needs you, T3).
            Key::Char(']') => {
                if let Some(t) = d.asks().find_map(|a| a.task_id.clone()) {
                    return Effect::OpenAsk(t);
                }
                // One with no task opens the answer box, as ⏎ on its 🙋 row does (#413).
                if let Some(a) = d.asks().find(|a| a.task_id.is_none()) {
                    return Effect::Answer(a.id.clone());
                }
                self.notice = Some(Notice {
                    lines: vec!["没有等你的事".into()],
                    error: false,
                });
            }
            Key::Char('n') => return Effect::NewTask,
            Key::Esc => self.notice = None,
            Key::Quit => return Effect::Quit,
            Key::Char(_) => {}
        }
        Effect::None
    }

    fn choose(&mut self, d: &Data) -> Effect {
        let Some(menu) = &mut self.menu else {
            return Effect::None;
        };
        let Some(action) = menu.items.get(menu.sel).cloned() else {
            return Effect::None;
        };
        let Some(n) = d.node(&menu.task) else {
            self.menu = None;
            return Effect::None;
        };
        let title = n.title.clone();
        let effect = match action {
            Action::Open => Effect::OpenTask(n.id.clone()),
            Action::Done | Action::Reopen => Effect::Call {
                label: format!("{}「{title}」", action.label()),
                method: "task.update",
                params: json!({"id": n.id, "expectVersion": n.version,
                    "patch": {"intent": if action == Action::Done { "done" } else { "todo" }}}),
                confirmed: false,
            },
            Action::StopRun => Effect::Call {
                label: format!("停止「{title}」的 agent"),
                method: "run.stop",
                params: json!({"id": n.current_run_id}),
                confirmed: true,
            },
            Action::Archive => Effect::Call {
                label: format!("归档「{title}」"),
                method: "task.archive",
                params: json!({"id": n.id, "stopRuns": true}),
                confirmed: false,
            },
            Action::ArchiveForce => {
                if !menu.armed {
                    menu.armed = true;
                    self.notice = Some(Notice {
                        lines: vec![format!(
                            "再按一次 ⏎ 归档「{title}」：工作区里没提交的改动会删掉，不能恢复（任务能恢复）。Esc 取消。"
                        )],
                        error: true,
                    });
                    return Effect::None;
                }
                Effect::Call {
                    label: format!("归档「{title}」"),
                    method: "task.archive",
                    params: json!({"id": n.id, "stopRuns": true, "force": true}),
                    confirmed: true,
                }
            }
            Action::Delete => {
                if !menu.armed {
                    menu.armed = true;
                    self.notice = Some(Notice {
                        lines: vec![format!(
                            "再按一次 ⏎ 删除「{title}」和它下面所有任务，不能恢复。Esc 取消。"
                        )],
                        error: true,
                    });
                    return Effect::None;
                }
                Effect::Call {
                    label: format!("删除「{title}」"),
                    method: "task.delete",
                    params: json!({"id": n.id, "force": true}),
                    confirmed: true,
                }
            }
        };
        self.menu = None;
        effect
    }

    /// A click selects; one on the selected task folds or unfolds its tree; a double click opens
    /// the task, like ⏎, and leaves its tree as it was.
    pub fn click(&mut self, d: &Data, y: u16, now: Instant) -> Effect {
        // A 🙋 row opens its tree on the card in one click: there is nothing else to do with it.
        if let Some((_, id)) = self.ask_hits.iter().find(|(row, _)| *row == y).cloned() {
            self.ask_sel = Some(id.clone());
            if let Some(a) = d.asks().find(|a| a.id == id) {
                return Self::open_ask(a);
            }
            return Effect::None;
        }
        let Some((_, id)) = self.hits.iter().find(|(row, _)| *row == y).cloned() else {
            self.last_click = None;
            return Effect::None;
        };
        self.ask_sel = None;
        let first = self.last_click.take();
        if let Some((_, _, folded)) = first.filter(|(row, at, _)| {
            *row == y && now.saturating_duration_since(*at) < super::task::DOUBLE_CLICK
        }) {
            if folded {
                self.fold(d, &id);
            }
            self.sel = Some(id.clone());
            return Effect::OpenTask(id);
        }
        let folded = self.sel.as_deref() == Some(id.as_str());
        if folded {
            self.fold(d, &id);
        } else {
            self.select(d, id);
        }
        self.last_click = Some((y, now, folded));
        Effect::None
    }

    fn fold(&mut self, d: &Data, id: &str) {
        if self.open(d).contains(id) {
            self.close(id);
        } else if d.children(id).next().is_some() {
            self.folded.remove(id);
            self.expanded.insert(id.to_owned());
        }
    }

    /// Selects a row; moving to another main task folds everything else back up, so only the
    /// current tree is ever open (Luke 12/20: "fold back up").
    fn select(&mut self, d: &Data, id: String) {
        if self.current_root(d).as_deref() != Some(d.root_of(&id)) {
            self.expanded.clear();
            self.folded.clear();
        }
        self.sel = Some(id);
    }

    fn close(&mut self, id: &str) {
        self.expanded.remove(id);
        self.folded.insert(id.to_owned());
    }

    /// The main task the person is on: the selected row's tree, or the first task before any pick.
    fn current_root(&self, d: &Data) -> Option<String> {
        match self.sel.as_deref().filter(|s| d.node(s).is_some()) {
            Some(s) => Some(d.root_of(s).to_owned()),
            None => d.top_level().next().map(|n| n.id.clone()),
        }
    }

    /// Unfolded trees: the current main task's unless folded by hand (Luke 12/20: the task you are
    /// on shows its subtasks without →), plus subtrees inside it opened by hand.
    fn open(&self, d: &Data) -> HashSet<String> {
        let mut open = self.expanded.clone();
        if let Some(r) = self.current_root(d).filter(|r| !self.folded.contains(r)) {
            open.insert(r);
        }
        open
    }

    pub fn wheel(&mut self, d: &Data, down: bool) {
        self.move_sel(d, if down { 1 } else { -1 });
    }

    pub fn toggle_tree(&mut self, d: &Data, id: &str) {
        self.select(d, id.to_owned());
        if self.open(d).contains(id) {
            self.close(id);
        } else {
            self.folded.remove(id);
            self.expanded.insert(id.to_owned());
        }
    }

    pub fn draw(&mut self, f: &mut Frame<'_>, d: &Data) {
        let area = f.area();
        let asks: Vec<_> = d.asks().collect();
        let asks_h = if asks.is_empty() {
            0
        } else {
            u16::try_from(asks.len().min(6) + 1).unwrap_or(7)
        };
        // The panel's own notice wins; otherwise a lost daemon says why here, in full (#261).
        let notice = self.notice.clone().or_else(|| disconnected_notice(d));
        let notice_h = notice.as_ref().map_or(0, |n| {
            let w = area.width.saturating_sub(2).max(1) as usize;
            let lines: usize = n.lines.iter().map(|l| l.width().div_ceil(w).max(1)).sum();
            u16::try_from(lines + 2)
                .unwrap_or(area.height / 2)
                .min(area.height / 2)
        });
        // Captain's pane is its real terminal: its model and last checkpoint read here (T3).
        let captain = d
            .captain
            .as_ref()
            .map(|c| pack(&c.parts(now_s()), usize::from(area.width)));
        let captain_h = captain
            .as_ref()
            .map_or(0, |c| u16::try_from(c.len().min(3)).unwrap_or(1));
        let buttons_h = self.buttons_height(area);
        let [list_r, asks_r, notice_r, captain_r, buttons_r, keys_r] = Layout::vertical([
            Constraint::Min(3),
            Constraint::Length(asks_h),
            Constraint::Length(notice_h),
            Constraint::Length(captain_h),
            Constraint::Length(buttons_h),
            Constraint::Length(2),
        ])
        .areas(area);
        self.draw_buttons(f, buttons_r);
        if let Some(c) = captain {
            let lines: Vec<Line<'_>> = c.into_iter().map(Line::raw).collect();
            f.render_widget(Paragraph::new(lines), captain_r);
        }
        self.draw_list(f, d, list_r);
        let ask_sel = self.selected_ask(d).map(|a| a.id.clone());
        self.ask_hits = if asks_h > 0 {
            draw_asks(f, d, &asks, ask_sel.as_deref(), asks_r)
        } else {
            Vec::new()
        };
        if let Some(n) = &notice {
            let style = if n.error {
                Style::default().fg(Color::Red)
            } else {
                Style::default().fg(Color::Green)
            };
            let p = Paragraph::new(
                n.lines
                    .iter()
                    .map(|l| Line::raw(l.clone()))
                    .collect::<Vec<_>>(),
            )
            .style(style)
            .wrap(Wrap { trim: false })
            .block(Block::default().borders(Borders::TOP));
            f.render_widget(p, notice_r);
        }
        let keys = if self.menu.is_some() {
            "↑↓ 选  ⏎ 执行  Esc 关"
        } else if ask_sel.is_some() {
            "↑↓ 选  ⏎ 去处理（在它的任务窗口）  ↑ 回到任务"
        } else {
            "↑↓ 选  ⏎ 打开  →← 展开  m 操作  ] 等你  n 新"
        };
        // The keys here move in the list; talking to Captain is in the pane to the right.
        let keys = format!("{keys}\n^b → Captain（跟它说话）");
        f.render_widget(
            Paragraph::new(keys).style(Style::default().fg(Color::DarkGray)),
            keys_r,
        );
        if let Some(menu) = &self.menu {
            self.menu_y = list_r.y + 1;
            draw_menu(f, menu, list_r);
        }
    }

    fn draw_list(&mut self, f: &mut Frame<'_>, d: &Data, area: Rect) {
        let title = if d.connected {
            " 主任务 ".to_owned()
        } else {
            // 32 columns: the raw error was cut mid-word here; it goes to the notice instead.
            " 主任务 · 未连接，重试中… ".to_owned()
        };
        let block = Block::default().borders(Borders::BOTTOM).title(title);
        let inner = block.inner(area);
        f.render_widget(block, area);
        self.hits.clear();
        let open = self.open(d);
        let rs = rows(d, &open);
        if !d.loaded {
            f.render_widget(Paragraph::new("加载中…").style(dim()), inner);
            return;
        }
        if rs.is_empty() {
            f.render_widget(
                Paragraph::new("还没有任务。跟 Captain 说要做什么，或 capi task new")
                    .style(dim())
                    .wrap(Wrap { trim: false }),
                inner,
            );
            return;
        }
        let sel = self.selected(d).map(|n| n.id.clone());
        let pos = sel
            .as_ref()
            .and_then(|s| rs.iter().position(|(_, n)| &n.id == s))
            .unwrap_or(0);
        let h = inner.height as usize;
        let top = (pos + 1).saturating_sub(h);
        for (i, (depth, n)) in rs.iter().enumerate().skip(top).take(h) {
            let y = inner.y + u16::try_from(i - top).unwrap_or(0);
            self.hits.push((y, n.id.clone()));
            let is_sel = sel.as_deref() == Some(n.id.as_str()) && self.ask_sel.is_none();
            let open = open.contains(&n.id);
            // Selecting a finished task counts as seeing it.
            if is_sel {
                self.watch.unseen.remove(&n.id);
            }
            let unseen = self.watch.unseen.contains(&n.id);
            let line = task_line(d, n, *depth, (is_sel, open, unseen), inner.width as usize);
            let base = if d.connected { Style::default() } else { dim() };
            let style = if is_sel {
                base.add_modifier(Modifier::REVERSED)
            } else {
                base
            };
            f.render_widget(
                Paragraph::new(line).style(style),
                Rect::new(inner.x, y, inner.width, 1),
            );
        }
    }
}

fn disconnected_notice(d: &Data) -> Option<Notice> {
    if d.connected {
        return None;
    }
    let mut lines = vec!["每秒自动重试，列表停在断开前".to_owned()];
    if let Some(e) = &d.error {
        lines.push(e.clone());
    }
    Some(Notice { lines, error: true })
}

fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

/// `▸ 🔄 Title ……… 3/4`, cut to `w` cells with the count kept.
fn task_line(
    d: &Data,
    n: &Node,
    depth: usize,
    (sel, open, unseen): (bool, bool, bool),
    w: usize,
) -> Line<'static> {
    let fold = if d.children(&n.id).next().is_none() {
        " "
    } else if open {
        "-"
    } else {
        "+"
    };
    let lead = format!(
        "{}{}{fold}{} ",
        if sel { "▸" } else { " " },
        "  ".repeat(depth),
        if unseen { "🔵" } else { icon_of(d, n) }
    );
    let mut right = String::new();
    // What the tree needs from the person, rolled up onto its main task: folded, the subtasks
    // that ask or failed are not on screen (DECISIONS §1).
    if depth == 0 && n.badges.asks_for_user > 0 {
        let _ = write!(right, " 🙋{}", n.badges.asks_for_user);
    }
    if depth == 0 && n.badges.failed > 0 {
        let _ = write!(right, " ❌{}", n.badges.failed);
    }
    if n.badges.total > 0 {
        let _ = write!(right, " {}/{}", n.badges.done, n.badges.total);
    }
    // The tree's spend, on main tasks: the list is where a runaway cost is seen first.
    if depth == 0 && n.badges.cost_usd > 0.0 {
        right.push(' ');
        right.push_str(&super::task::tree::usd(
            n.badges.cost_usd,
            n.badges.cost_is_estimate,
        ));
    }
    let room = w.saturating_sub(lead.width() + right.width());
    let title = fit(&n.title, room);
    let pad = room.saturating_sub(title.width());
    Line::from(vec![
        Span::raw(lead),
        Span::raw(title),
        Span::raw(" ".repeat(pad)),
        Span::styled(right, dim()),
    ])
}

/// Cut to `w` cells, with … when cut.
#[must_use]
pub fn fit(s: &str, w: usize) -> String {
    if s.width() <= w {
        return s.to_owned();
    }
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        let cw = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
        if used + cw + 1 > w {
            break;
        }
        out.push(c);
        used += cw;
    }
    if w > 0 {
        out.push('…');
    }
    out
}

/// The 🙋 list under the tasks, with a count per kind; returns row y → ask id for clicks.
fn draw_asks(
    frame: &mut Frame<'_>,
    data: &Data,
    asks: &[&super::model::Ask],
    sel: Option<&str>,
    area: Rect,
) -> Vec<(u16, String)> {
    let width = area.width as usize;
    let mut kinds: Vec<(&str, usize)> = Vec::new();
    for ask in asks {
        let kind = match ask.kind.as_str() {
            "permission" => "权限",
            "question" => "提问",
            "review" => "评审",
            _ => "其他",
        };
        match kinds.iter_mut().find(|(n, _)| *n == kind) {
            Some((_, c)) => *c += 1,
            None => kinds.push((kind, 1)),
        }
    }
    let mut by_kind = String::new();
    for (k, c) in &kinds {
        let _ = write!(by_kind, " · {k} {c}");
    }
    let mut lines = vec![Line::styled(
        fit(&format!("🙋 等你 {}{by_kind}", asks.len()), width),
        Style::default().add_modifier(Modifier::BOLD),
    )];
    let rows = area.height.saturating_sub(1) as usize;
    // Keep the selected ask in view when there are more than fit.
    let at = sel
        .and_then(|s| asks.iter().position(|a| a.id == s))
        .unwrap_or(0);
    let top = (at + 1).saturating_sub(rows);
    let mut hits = Vec::new();
    for (i, a) in asks.iter().enumerate().skip(top).take(rows) {
        let task = a
            .task_id
            .as_deref()
            .and_then(|t| data.node(t))
            .map_or(String::new(), |n| format!("{}：", n.title));
        let said = super::task::askview::person_text(a);
        let body = said
            .as_deref()
            .unwrap_or(&a.body)
            .lines()
            .next()
            .unwrap_or("");
        let style = if sel == Some(a.id.as_str()) {
            Style::default().add_modifier(Modifier::REVERSED)
        } else {
            Style::default()
        };
        hits.push((
            area.y + u16::try_from(i - top + 1).unwrap_or(0),
            a.id.clone(),
        ));
        lines.push(Line::styled(fit(&format!(" · {task}{body}"), width), style));
    }
    frame.render_widget(Paragraph::new(lines), area);
    hits
}

fn draw_menu(f: &mut Frame<'_>, menu: &Menu, within: Rect) {
    let w = menu
        .items
        .iter()
        .map(|a| a.label().width() + 7)
        .max()
        .unwrap_or(10)
        // As wide as the list: a narrower box left the selected row's highlight showing at its right.
        .max(within.width as usize)
        .min(within.width as usize);
    let h = menu.items.len() + 2;
    let r = Rect::new(
        within.x + 1,
        within.y + 1,
        u16::try_from(w)
            .unwrap_or(within.width)
            .min(within.width.saturating_sub(1)),
        u16::try_from(h)
            .unwrap_or(within.height)
            .min(within.height.saturating_sub(1)),
    );
    let lines: Vec<Line<'_>> = menu
        .items
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let style = if i == menu.sel {
                Style::default().add_modifier(Modifier::REVERSED)
            } else {
                Style::default()
            };
            Line::styled(format!(" {} {} ", a.emoji(), a.label()), style)
        })
        .collect();
    f.render_widget(Clear, r);
    f.render_widget(
        Paragraph::new(lines).block(Block::default().borders(Borders::ALL).title(" 操作 ")),
        r,
    );
}

/// Turns finished calls into notices. Kept apart from drawing so tests drive it directly.
#[derive(Debug, Default)]
pub struct Pending {
    calls: Vec<(String, Receiver<Result<Value, CaptainError>>)>,
}

impl Pending {
    pub fn push(&mut self, label: String, rx: Receiver<Result<Value, CaptainError>>) {
        self.calls.push((label, rx));
    }

    /// Notices for the calls that finished since the last poll.
    pub fn poll(&mut self) -> Vec<Notice> {
        let mut out = Vec::new();
        self.calls.retain(|(label, rx)| match rx.try_recv() {
            Ok(Ok(_)) => {
                out.push(Notice {
                    lines: vec![format!("{label}：好了")],
                    error: false,
                });
                false
            }
            Ok(Err(e)) => {
                out.push(Notice {
                    lines: error_lines(label, &e),
                    error: true,
                });
                false
            }
            Err(std::sync::mpsc::TryRecvError::Empty) => true,
            Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
        });
        out
    }
}

#[must_use]
pub fn call_options(confirmed: bool) -> CallOptions {
    CallOptions {
        confirmed,
        ..CallOptions::default()
    }
}

/// Joins `parts` with ` · ` into lines no wider than `width`, breaking only between parts.
fn pack(parts: &[String], width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    for p in parts {
        match lines.last_mut() {
            Some(l) if l.width() + 3 + p.width() <= width => {
                l.push_str(" · ");
                l.push_str(p);
            }
            _ => lines.push(p.clone()),
        }
    }
    lines
}

fn now_s() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(0))
}

#[cfg(test)]
mod tests;
