//! `capi panel sidebar`: the narrow left panel of Home (V2-RUST §4): top-level tasks with progress,
//! their trees on demand, 🙋 what waits on the person, and actions on a whole task right there
//! (Luke 12/18: done, archive, delete from the list). Keys stay on screen (§9 #7); errors show in
//! full, issue by issue, instead of one cut-off red line (§9 #10).

use std::collections::HashSet;
use std::sync::mpsc::Receiver;

use captain_client::CallOptions;
use captain_protocol::{CaptainError, ErrorCode};
use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Clear, Paragraph, Wrap};
use serde_json::{Value, json};
use unicode_width::UnicodeWidthStr;

use super::model::{Data, Node, icon_of};
use std::fmt::Write as _;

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
    Quit,
}

#[derive(Debug, Default)]
pub struct Sidebar {
    sel: Option<String>,
    expanded: HashSet<String>,
    menu: Option<Menu>,
    pub notice: Option<Notice>,
    /// Row y → task id, from the last draw (mouse hits).
    hits: Vec<(u16, String)>,
    /// The 🙋 等你 row selected (an ask id): ↓ past the last task goes into that list (#263).
    ask_sel: Option<String>,
    /// Row y → ask id, from the last draw.
    ask_hits: Vec<(u16, String)>,
    watch: Watch,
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
        let rs = rows(d, &self.expanded);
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
        let rs = rows(d, &self.expanded);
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
        self.sel = Some(rs[next].1.id.clone());
    }

    /// The ask row selected, while it is still open.
    fn selected_ask<'a>(&self, d: &'a Data) -> Option<&'a super::model::Ask> {
        let id = self.ask_sel.as_deref()?;
        d.asks().find(|a| a.id == id)
    }

    /// Opens the ask's tree in its window, on the ask's card.
    fn open_ask(&mut self, a: &super::model::Ask) -> Effect {
        if let Some(t) = &a.task_id {
            return Effect::OpenTask(t.clone());
        }
        self.notice = Some(Notice {
            lines: vec!["这件事不属于哪个任务：在 Captain 那边回答".into()],
            error: false,
        });
        Effect::None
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
                Key::Esc | Key::Menu | Key::Left => self.menu = None,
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
                Key::Enter | Key::Right => return self.open_ask(a),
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
                if let Some(n) = self.selected(d) {
                    self.expanded.insert(n.id.clone());
                }
            }
            Key::Left | Key::Char('h') => {
                if let Some(n) = self.selected(d) {
                    if self.expanded.remove(&n.id) {
                        return Effect::None;
                    }
                    // On a child: go up to its parent and fold it.
                    if let Some(p) = n.parent_id.clone() {
                        self.expanded.remove(&p);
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
                    return Effect::OpenTask(t);
                }
                self.notice = Some(Notice {
                    lines: vec!["没有等你的事".into()],
                    error: false,
                });
            }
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

    pub fn click(&mut self, d: &Data, y: u16) -> Effect {
        // A 🙋 row opens its tree on the card in one click: there is nothing else to do with it.
        if let Some((_, id)) = self.ask_hits.iter().find(|(row, _)| *row == y).cloned() {
            self.ask_sel = Some(id.clone());
            if let Some(a) = d.asks().find(|a| a.id == id) {
                return self.open_ask(a);
            }
            return Effect::None;
        }
        let Some((_, id)) = self.hits.iter().find(|(row, _)| *row == y).cloned() else {
            return Effect::None;
        };
        self.ask_sel = None;
        if self.sel.as_deref() == Some(id.as_str()) {
            // A second click on the selected task folds or unfolds its tree.
            if !self.expanded.remove(&id) && d.children(&id).next().is_some() {
                self.expanded.insert(id);
            }
        } else {
            self.sel = Some(id);
        }
        Effect::None
    }

    pub fn wheel(&mut self, d: &Data, down: bool) {
        self.move_sel(d, if down { 1 } else { -1 });
    }

    pub fn toggle_tree(&mut self, id: &str) {
        if !self.expanded.remove(id) {
            self.expanded.insert(id.to_owned());
        }
        self.sel = Some(id.to_owned());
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
        let [list_r, asks_r, notice_r, captain_r, keys_r] = Layout::vertical([
            Constraint::Min(3),
            Constraint::Length(asks_h),
            Constraint::Length(notice_h),
            Constraint::Length(captain_h),
            Constraint::Length(1),
        ])
        .areas(area);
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
            "↑↓ 选  ⏎ 打开  →← 展开  m 操作  ] 等你"
        };
        f.render_widget(
            Paragraph::new(keys).style(Style::default().fg(Color::DarkGray)),
            keys_r,
        );
        if let Some(menu) = &self.menu {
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
        let rs = rows(d, &self.expanded);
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
            let open = self.expanded.contains(&n.id);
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
    let mut right = if n.badges.total > 0 {
        format!(" {}/{}", n.badges.done, n.badges.total)
    } else {
        String::new()
    };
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
        let body = a.body.lines().next().unwrap_or("");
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
        .map(|a| a.label().width() + 4)
        .max()
        .unwrap_or(10)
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
            } else if *a == Action::Delete {
                Style::default().fg(Color::Red)
            } else {
                Style::default()
            };
            Line::styled(format!(" {} ", a.label()), style)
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
mod tests {
    #[test]
    fn captain_line_breaks_between_parts() {
        let parts: Vec<String> = ["captain 💤", "opus", "checkpoint 刚刚"]
            .iter()
            .map(|p| (*p).to_owned())
            .collect();
        assert_eq!(
            super::pack(&parts, 32),
            ["captain 💤 · opus", "checkpoint 刚刚"]
        );
        assert_eq!(
            super::pack(&parts, 80),
            ["captain 💤 · opus · checkpoint 刚刚"]
        );
    }

    use super::*;
    use crate::panel::model::{Badges, Node};
    use captain_protocol::ErrorCode;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn data() -> Data {
        let n = |id: &str, parent: Option<&str>, title: &str| Node {
            id: id.into(),
            title: title.into(),
            parent_id: parent.map(Into::into),
            display_state: "todo".into(),
            intent: "todo".into(),
            version: 2,
            ..Node::default()
        };
        let mut root = n("t_1", None, "上线个人博客");
        root.badges = Badges {
            done: 1,
            total: 3,
            ..Badges::default()
        };
        Data {
            nodes: vec![
                root,
                n("t_2", Some("t_1"), "写文章"),
                n("t_3", None, "Fix CI"),
            ],
            loaded: true,
            connected: true,
            ..Data::default()
        }
    }

    #[test]
    fn an_offline_notice_goes_once_connected_again() {
        let mut d = data();
        let mut s = Sidebar::default();
        let e = CaptainError::new(ErrorCode::DaemonUnavailable, "not connected to captaind");
        s.notice = Some(Notice {
            lines: error_lines("归档", &e),
            error: true,
        });
        d.connected = false;
        s.notifications(&d);
        assert!(s.notice.is_some());
        d.connected = true;
        s.notifications(&d);
        assert_eq!(s.notice, None);
    }

    #[test]
    fn asks_rows_take_the_cursor_and_a_click_and_say_their_kinds() {
        use crate::panel::model::{Ask, AskTree};
        let mut d = data();
        let ask = |id: &str, task: &str, kind: &str, body: &str| Ask {
            id: id.into(),
            task_id: Some(task.into()),
            kind: kind.into(),
            body: body.into(),
            state: "open".into(),
            ..Ask::default()
        };
        d.ask_trees = vec![AskTree {
            root_id: "t_1".into(),
            title: "上线个人博客".into(),
            asks: vec![
                ask("a_1", "t_2", "permission", "写 notes 外的文件"),
                ask("a_2", "t_2", "question", "用哪个域名？"),
            ],
        }];
        let mut s = Sidebar::default();
        let out = screen(&mut s, &d, 50, 14);
        assert!(out.contains("🙋 等你 2 · 权限 1 · 提问 1"), "{out}");
        // ↓ past the last task goes into the list; ⏎ opens the ask's tree on its card (#263).
        for _ in 0..3 {
            s.key(&d, &Key::Down);
        }
        let out = screen(&mut s, &d, 50, 14);
        assert!(out.contains("⏎ 去处理"), "{out}");
        assert_eq!(s.key(&d, &Key::Enter), Effect::OpenTask("t_2".into()));
        s.key(&d, &Key::Down);
        assert_eq!(s.ask_sel.as_deref(), Some("a_2"));
        s.key(&d, &Key::Up);
        s.key(&d, &Key::Up);
        assert_eq!(s.ask_sel, None);
        // A click on a 🙋 row opens it in one go.
        screen(&mut s, &d, 50, 14);
        let (y, _) = s.ask_hits[1].clone();
        assert_eq!(s.click(&d, y), Effect::OpenTask("t_2".into()));
        assert_eq!(s.ask_sel.as_deref(), Some("a_2"));
    }

    fn screen(side: &mut Sidebar, data: &Data, w: u16, h: u16) -> String {
        let mut term = Terminal::new(TestBackend::new(w, h)).unwrap();
        term.draw(|f| side.draw(f, data)).unwrap();
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| {
                let mut line = String::new();
                let mut x = 0;
                while x < w {
                    let sym = buf[(x, y)].symbol();
                    line.push_str(sym);
                    // A wide glyph's second cell is padding.
                    x += u16::try_from(sym.width().max(1)).unwrap();
                }
                line.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    // #261: the title showed "未连接 captaind is not", the English error cut at 32 columns.
    #[test]
    fn lost_daemon_says_so_in_chinese_and_shows_the_whole_error() {
        let mut d = data();
        d.connected = false;
        d.error = Some("captaind is not running (no socket)".into());
        let mut s = Sidebar::default();
        let out = screen(&mut s, &d, 32, 14);
        assert!(out.contains("未连接，重试中…"), "{out}");
        assert!(
            !out.lines().next().unwrap_or("").contains("is not"),
            "{out}"
        );
        assert!(
            out.contains("is not running"),
            "full error in the notice: {out}"
        );
    }

    #[test]
    fn lists_top_level_tasks_with_progress_and_keys() {
        let d = data();
        let mut s = Sidebar::default();
        let out = screen(&mut s, &d, 32, 8);
        assert!(out.contains("主任务"), "{out}");
        assert!(out.contains("上线个人博客"), "{out}");
        assert!(out.contains("1/3"), "{out}");
        assert!(!out.contains("写文章"), "children stay folded: {out}");
        assert!(out.contains("m 操作"), "{out}");
        s.key(&d, &Key::Right);
        assert!(screen(&mut s, &d, 32, 8).contains("写文章"));
    }

    #[test]
    fn menu_marks_done_with_the_current_version() {
        let d = data();
        let mut s = Sidebar::default();
        assert_eq!(s.key(&d, &Key::Char('m')), Effect::None);
        s.key(&d, &Key::Down);
        let Effect::Call { method, params, .. } = s.key(&d, &Key::Enter) else {
            panic!("expected a call")
        };
        assert_eq!(method, "task.update");
        assert_eq!(params["expectVersion"], 2);
        assert_eq!(params["patch"]["intent"], "done");
    }

    #[test]
    fn delete_needs_a_second_press() {
        let d = data();
        let mut s = Sidebar::default();
        s.key(&d, &Key::Char('m'));
        for _ in 0..5 {
            s.key(&d, &Key::Down);
        }
        assert_eq!(s.key(&d, &Key::Enter), Effect::None);
        assert!(s.notice.as_ref().unwrap().lines[0].contains("再按一次"));
        let Effect::Call {
            method, confirmed, ..
        } = s.key(&d, &Key::Enter)
        else {
            panic!("expected a call")
        };
        assert_eq!((method, confirmed), ("task.delete", true));
    }

    #[test]
    fn uncommitted_work_is_explained_with_the_way_forward() {
        let e = CaptainError::new(
            ErrorCode::Forbidden,
            "1 worktree(s) have uncommitted changes: /w/t_1",
        )
        .with_hint("commit or stash them, or pass --force to remove them anyway")
        .with_data(
            serde_json::json!({"dirtyWorktrees": [{"path": "/w/t_1", "files": ["notes.md"]}]}),
        );
        let lines = error_lines("归档「A」", &e);
        let all = lines.join("\n");
        assert!(all.contains("1 个工作区有没提交的改动"), "{all}");
        assert!(all.contains("notes.md（/w/t_1）"), "{all}");
        assert!(all.contains("归档，丢弃没提交的改动"), "{all}");
        assert!(!all.contains("--force"), "{all}");
    }

    #[test]
    fn refused_approval_lists_every_missing_field() {
        let e = CaptainError::new(ErrorCode::Validation, "9 leaves are not ready").with_data(
            json!({"issues": [
                {"path": "写文章", "message": "missing brief"},
                {"path": "配域名", "message": "missing acceptance"}
            ]}),
        );
        let lines = error_lines("批准", &e);
        assert_eq!(lines.len(), 3);
        assert_eq!(lines[1], "· 写文章：missing brief");
        let mut s = Sidebar {
            notice: Some(Notice { lines, error: true }),
            ..Sidebar::default()
        };
        let out = screen(&mut s, &data(), 24, 14);
        assert!(out.contains("acceptance"), "wraps, never cut: {out}");
    }

    #[test]
    fn fit_cuts_wide_text_by_cells() {
        assert_eq!(fit("上线个人博客", 7), "上线个…");
        assert_eq!(fit("abc", 3), "abc");
    }
}
