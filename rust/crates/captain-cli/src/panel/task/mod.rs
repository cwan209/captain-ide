//! `capi panel task <root>`: the task page, left of the agent pane in a main task's window
//! (V2-RUST §4). This module is the frame: the top bar with the root's progress and the tabs, the
//! selected node (shared by every tab), key and mouse routing, a one-line prompt, notices, and the
//! key hints that stay at the bottom (§9 #7).
//!
//! Each tab is a [`View`] in its own module, with pure `draw`/`key` functions the frame calls: the
//! view never talks to the daemon itself, it returns an [`Effect`] and gets answers back through
//! [`View::reply`] and [`View::prompted`]. A view that keeps its own data (plan docs, comments,
//! diffs) fetches it from [`View::changed`], which runs whenever the daemon's state moved.

pub mod asks;
pub mod code;
pub mod comments;
pub mod markdown;
pub mod plan;
pub mod plandata;
pub mod planfetch;
pub mod report;
pub mod review;
pub mod ship;
pub mod tree;

use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use captain_client::{CallOptions, Env};
use captain_protocol::{CaptainError, ErrorCode};
use crossterm::event::{
    self, DisableMouseCapture, EnableMouseCapture, Event, KeyCode, KeyEvent, KeyEventKind,
    KeyModifiers, MouseButton, MouseEvent, MouseEventKind,
};
use crossterm::execute;
use crossterm::terminal::{
    EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
};
use ratatui::Frame;
use ratatui::Terminal;
use ratatui::backend::CrosstermBackend;
use ratatui::layout::{Constraint, Layout, Position, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use serde_json::Value;

use crate::panel::edit;
use unicode_width::UnicodeWidthStr;

use super::model::{Data, Node, icon_of};
use super::sidebar::{Notice, call_options, error_lines, fit};
use super::store::Store;

/// Rows a long prompt input may take before it scrolls.
const PROMPT_ROWS: usize = 4;

/// How long a success notice stays; errors stay until Esc.
const NOTICE_FOR: Duration = Duration::from_secs(5);
/// Two clicks on the same cell within this are a double click.
const DOUBLE_CLICK: Duration = Duration::from_millis(400);

/// What a view asks the frame to do.
#[derive(Debug, Clone, PartialEq)]
pub enum Effect {
    None,
    /// Send a call. The label names it in the notice that reports the outcome; with `then`, the
    /// view also gets the result through [`View::reply`] under that tag.
    Call {
        label: String,
        method: &'static str,
        params: Value,
        confirmed: bool,
        then: Option<String>,
    },
    /// Read something for the view: the result, error included, goes only to [`View::reply`].
    Fetch {
        tag: String,
        method: &'static str,
        params: Value,
    },
    /// A dry run of a call (what a delete would remove): the result goes to [`View::reply`].
    Preview {
        tag: String,
        method: &'static str,
        params: Value,
    },
    /// Select a node of the tree; every tab follows it.
    Select(String),
    /// Switch to the tab at this index.
    Tab(usize),
    /// Ask for one line of text; [`View::prompted`] gets it under `tag` (Esc cancels).
    Prompt {
        label: String,
        tag: String,
        initial: String,
    },
    Notice(Notice),
    /// Show text over the page (a diff, a long output); scrolls, `q`/Esc closes it. With `diff`,
    /// `+`/`-`/`@@` lines are coloured.
    Overlay {
        title: String,
        lines: Vec<String>,
        diff: bool,
    },
    /// Show another main task's page (its window, opened if need be), with `select` selected.
    OpenElsewhere {
        root: String,
        select: Option<String>,
    },
    /// Move the keyboard to the agent pane of this window.
    FocusAgent,
    Many(Vec<Effect>),
    Quit,
}

impl Effect {
    /// A call whose answer only matters as a notice.
    #[must_use]
    pub fn call(label: impl Into<String>, method: &'static str, params: Value) -> Self {
        Self::Call {
            label: label.into(),
            method,
            params,
            confirmed: false,
            then: None,
        }
    }

    #[must_use]
    pub fn error(lines: Vec<String>) -> Self {
        Self::Notice(Notice { lines, error: true })
    }

    #[must_use]
    pub fn info(line: impl Into<String>) -> Self {
        Self::Notice(Notice {
            lines: vec![line.into()],
            error: false,
        })
    }
}

/// A mouse event, already sorted by the frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mouse {
    Click,
    Double,
    Right,
    WheelUp,
    WheelDown,
}

/// What every view sees: the daemon's state and the page's place in it.
#[derive(Debug, Clone, Copy)]
pub struct Cx<'a> {
    pub data: &'a Data,
    /// The main task this page is about.
    pub root: &'a str,
    /// The selected node: the root until the person picks another, never a node outside the tree.
    pub sel: &'a str,
}

impl<'a> Cx<'a> {
    #[must_use]
    pub fn root_node(&self) -> Option<&'a Node> {
        self.data.node(self.root)
    }

    #[must_use]
    pub fn sel_node(&self) -> Option<&'a Node> {
        self.data.node(self.sel)
    }

    /// The root's tree, depth-first (archived nodes left out).
    #[must_use]
    pub fn tree(&self) -> Vec<(usize, &'a Node)> {
        fn walk<'a>(d: &'a Data, n: &'a Node, depth: usize, out: &mut Vec<(usize, &'a Node)>) {
            out.push((depth, n));
            for c in d.children(&n.id) {
                walk(d, c, depth + 1, out);
            }
        }
        let mut out = Vec::new();
        if let Some(r) = self.root_node() {
            walk(self.data, r, 0, &mut out);
        }
        out
    }
}

/// One tab of the task page.
pub trait View: std::fmt::Debug {
    /// The tab's name in the top bar, after its number.
    fn title(&self) -> &'static str;
    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>);
    fn key(&mut self, key: &KeyEvent, cx: &Cx<'_>) -> Effect;
    /// Key hints for the bottom line, like `m 操作`.
    fn hints(&self, cx: &Cx<'_>) -> Vec<String>;
    /// `x`, `y` are absolute; the view keeps the hit areas of its last draw.
    fn mouse(&mut self, _m: Mouse, _x: u16, _y: u16, _cx: &Cx<'_>) -> Effect {
        Effect::None
    }
    /// The daemon's state moved (or the selection did): fetch what the view keeps for itself.
    fn changed(&mut self, _cx: &Cx<'_>) -> Effect {
        Effect::None
    }
    /// The answer to a `Fetch`, or to a `Call` with `then`.
    fn reply(&mut self, _tag: &str, _result: Result<Value, CaptainError>, _cx: &Cx<'_>) -> Effect {
        Effect::None
    }
    /// The text typed into a prompt the view asked for.
    fn prompted(&mut self, _tag: &str, _text: String, _cx: &Cx<'_>) -> Effect {
        Effect::None
    }
    /// True while the view reads keys itself (an inline editor): digits then reach the view
    /// instead of switching tabs.
    fn typing(&self) -> bool {
        false
    }
    /// The frame took input the view never saw (Esc that only cleared a notice, another tab, a
    /// prompt or overlay): drop any half-done press-twice action (#247). A lone second press
    /// later must only ask again.
    fn disarm(&mut self) {}
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Overlay {
    title: String,
    lines: Vec<String>,
    diff: bool,
    scroll: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Prompt {
    label: String,
    tag: String,
    text: String,
    /// Cursor, a byte offset into `text`.
    cur: usize,
    view: usize,
}

/// The task page's state, with no terminal or daemon in it: tests drive it directly.
#[derive(Debug)]
pub struct Page {
    pub root: String,
    pub tab: usize,
    sel: Option<String>,
    pub views: Vec<Box<dyn View>>,
    pub notice: Option<Notice>,
    prompt: Option<Prompt>,
    overlay: Option<Overlay>,
    /// Tab label x ranges in the top bar, from the last draw.
    tab_hits: Vec<(u16, u16)>,
    body: Rect,
}

/// What the page wants from its host after a key or a click.
#[derive(Debug, Clone, PartialEq)]
pub enum Out {
    Call {
        label: Option<String>,
        method: &'static str,
        params: Value,
        confirmed: bool,
        dry_run: bool,
        /// View index and tag to hand the result to; the view then says what happened, the
        /// frame shows no notice of its own.
        reply: Option<(usize, String)>,
    },
    OpenElsewhere {
        root: String,
        select: Option<String>,
    },
    FocusAgent,
    Quit,
}

impl Page {
    #[must_use]
    pub fn new(root: String) -> Self {
        Self::with_views(root, default_views())
    }

    /// Starts with `node` selected (a page opened to show one node, say by `]` from another tree).
    pub fn select(&mut self, node: Option<String>) {
        self.sel = node;
    }

    #[must_use]
    pub fn with_views(root: String, views: Vec<Box<dyn View>>) -> Self {
        Self {
            root,
            tab: 0,
            sel: None,
            views,
            notice: None,
            prompt: None,
            overlay: None,
            tab_hits: Vec::new(),
            body: Rect::default(),
        }
    }

    /// The selected node, falling back to the root when the selection left the tree.
    #[must_use]
    pub fn sel<'a>(&'a self, d: &Data) -> &'a str {
        match &self.sel {
            Some(s) if d.node(s).is_some() && d.root_of(s) == self.root => s,
            _ => &self.root,
        }
    }

    /// Lets the current view act on new state (and every view, so each tab is ready when shown).
    pub fn changed(&mut self, d: &Data) -> Vec<Out> {
        if crate::panel::sidebar::stale_offline(self.notice.as_ref(), d) {
            self.notice = None;
        }
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        let effects: Vec<(usize, Effect)> = self
            .views
            .iter_mut()
            .enumerate()
            .map(|(i, v)| (i, v.changed(&cx)))
            .collect();
        let mut out = Vec::new();
        for (i, e) in effects {
            self.apply(i, e, d, &mut out);
        }
        out
    }

    pub fn key(&mut self, k: &KeyEvent, d: &Data) -> Vec<Out> {
        let mut out = Vec::new();
        if k.code == KeyCode::Char('c') && k.modifiers.contains(KeyModifiers::CONTROL) {
            return vec![Out::Quit];
        }
        if let Some(p) = &mut self.prompt {
            match k.code {
                KeyCode::Esc => self.prompt = None,
                // ⌥⏎ (or ^J) keeps a line break in multi-line fields; it is saved as one.
                KeyCode::Enter if k.modifiers.contains(KeyModifiers::ALT) => {
                    edit::insert(&mut p.text, &mut p.cur, " ⏎ ");
                }
                KeyCode::Char('j') if k.modifiers.contains(KeyModifiers::CONTROL) => {
                    edit::insert(&mut p.text, &mut p.cur, " ⏎ ");
                }
                KeyCode::Enter => {
                    if let Some(p) = self.prompt.take() {
                        let sel = self.sel(d).to_owned();
                        let cx = Cx {
                            data: d,
                            root: &self.root,
                            sel: &sel,
                        };
                        let e = self
                            .views
                            .get_mut(p.view)
                            .map_or(Effect::None, |v| v.prompted(&p.tag, p.text, &cx));
                        self.apply(p.view, e, d, &mut out);
                    }
                }
                _ => {
                    edit::key(&mut p.text, &mut p.cur, k);
                }
            }
            return out;
        }
        if let Some(o) = &mut self.overlay {
            let page = self.body.height.saturating_sub(2).max(1) as usize;
            let max = o.lines.len().saturating_sub(page);
            match k.code {
                KeyCode::Esc | KeyCode::Char('q') => self.overlay = None,
                KeyCode::Down | KeyCode::Char('j') => o.scroll = (o.scroll + 1).min(max),
                KeyCode::Up | KeyCode::Char('k') => o.scroll = o.scroll.saturating_sub(1),
                KeyCode::PageDown | KeyCode::Char(' ') => o.scroll = (o.scroll + page).min(max),
                KeyCode::PageUp => o.scroll = o.scroll.saturating_sub(page),
                KeyCode::Home | KeyCode::Char('g') => o.scroll = 0,
                KeyCode::End | KeyCode::Char('G') => o.scroll = max,
                _ => {}
            }
            return out;
        }
        if k.code == KeyCode::Esc && self.notice.is_some() {
            self.notice = None;
            self.disarm();
            return out;
        }
        let typing = self.views.get(self.tab).is_some_and(|v| v.typing());
        if !typing
            && let KeyCode::Char(c @ '1'..='9') = k.code
            && k.modifiers.difference(KeyModifiers::SHIFT).is_empty()
        {
            let i = (c as usize) - ('1' as usize);
            if i < self.views.len() {
                self.switch(i, d, &mut out);
            }
            return out;
        }
        let tab = self.tab;
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        let e = self
            .views
            .get_mut(tab)
            .map_or(Effect::None, |v| v.key(k, &cx));
        self.apply(tab, e, d, &mut out);
        out
    }

    pub fn mouse(&mut self, kind: Mouse, col: u16, row: u16, d: &Data) -> Vec<Out> {
        let mut out = Vec::new();
        if !self.body.contains(Position::new(col, row)) {
            self.disarm();
        }
        if row == 0 && kind == Mouse::Click {
            if let Some(i) = self
                .tab_hits
                .iter()
                .position(|(a, b)| col >= *a && col < *b)
            {
                self.switch(i, d, &mut out);
            }
            return out;
        }
        if !self.body.contains(Position::new(col, row)) {
            return out;
        }
        let tab = self.tab;
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        let e = self
            .views
            .get_mut(tab)
            .map_or(Effect::None, |v| v.mouse(kind, col, row, &cx));
        self.apply(tab, e, d, &mut out);
        out
    }

    /// The answer to a call that asked for one.
    pub fn reply(
        &mut self,
        view: usize,
        tag: &str,
        result: Result<Value, CaptainError>,
        d: &Data,
    ) -> Vec<Out> {
        let mut out = Vec::new();
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        let e = self
            .views
            .get_mut(view)
            .map_or(Effect::None, |v| v.reply(tag, result, &cx));
        self.apply(view, e, d, &mut out);
        out
    }

    fn disarm(&mut self) {
        for v in &mut self.views {
            v.disarm();
        }
    }

    fn switch(&mut self, i: usize, d: &Data, out: &mut Vec<Out>) {
        self.disarm();
        self.tab = i;
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        let e = self
            .views
            .get_mut(i)
            .map_or(Effect::None, |v| v.changed(&cx));
        self.apply(i, e, d, out);
    }

    fn apply(&mut self, view: usize, e: Effect, d: &Data, out: &mut Vec<Out>) {
        match e {
            Effect::None => {}
            Effect::Quit => out.push(Out::Quit),
            Effect::Call {
                label,
                method,
                params,
                confirmed,
                then,
            } => out.push(Out::Call {
                label: Some(label),
                method,
                params,
                confirmed,
                dry_run: false,
                reply: then.map(|t| (view, t)),
            }),
            Effect::Fetch {
                tag,
                method,
                params,
            } => out.push(Out::Call {
                label: None,
                method,
                params,
                confirmed: false,
                dry_run: false,
                reply: Some((view, tag)),
            }),
            Effect::Preview {
                tag,
                method,
                params,
            } => out.push(Out::Call {
                label: None,
                method,
                params,
                confirmed: false,
                dry_run: true,
                reply: Some((view, tag)),
            }),
            Effect::Select(id) => {
                if self.sel.as_deref() != Some(id.as_str()) {
                    self.sel = Some(id);
                    // Tabs that show the selected node refetch for it.
                    for e in self.changed(d) {
                        out.push(e);
                    }
                }
            }
            Effect::Tab(i) => {
                if i < self.views.len() {
                    self.switch(i, d, out);
                }
            }
            Effect::Prompt {
                label,
                tag,
                initial,
            } => {
                self.disarm();
                self.prompt = Some(Prompt {
                    label,
                    tag,
                    cur: initial.len(),
                    text: initial,
                    view,
                });
            }
            Effect::Notice(n) => self.notice = Some(n),
            Effect::Overlay { title, lines, diff } => {
                self.disarm();
                self.overlay = Some(Overlay {
                    title,
                    lines,
                    diff,
                    scroll: 0,
                });
            }
            Effect::OpenElsewhere { root, select } => {
                if root == self.root {
                    if let Some(s) = select {
                        self.apply(view, Effect::Select(s), d, out);
                    }
                } else {
                    out.push(Out::OpenElsewhere { root, select });
                }
            }
            Effect::FocusAgent => out.push(Out::FocusAgent),
            Effect::Many(es) => {
                for e in es {
                    self.apply(view, e, d, out);
                }
            }
        }
    }

    pub fn draw(&mut self, f: &mut Frame<'_>, d: &Data) {
        let area = f.area();
        // Word wrap can take more rows than width / columns (a long path, CJK that can't split):
        // measure it the way it is drawn, or the end of the notice ("再按 enter 确认…") is cut off.
        let notice_h = self.notice.as_ref().map_or(0, |n| {
            let lines = notice_paragraph(n).line_count(area.width.max(1));
            u16::try_from(lines)
                .unwrap_or(area.height / 2)
                .min(area.height / 2)
        });
        // A long input wraps onto more rows (up to a few), so its start stays in sight (#307).
        let prompt_rows = self.prompt.as_ref().map(|p| {
            edit::rows(
                &format!("{}：", p.label),
                &p.text,
                p.cur,
                usize::from(area.width.max(2)),
            )
        });
        let prompt_h = prompt_rows.as_ref().map_or(0, |(r, _, _)| {
            u16::try_from(r.len().min(PROMPT_ROWS)).unwrap_or(1)
        });
        let [top_r, body_r, notice_r, prompt_r, keys_r] = Layout::vertical([
            Constraint::Length(1),
            Constraint::Min(1),
            Constraint::Length(notice_h),
            Constraint::Length(prompt_h),
            Constraint::Length(1),
        ])
        .areas(area);
        self.body = body_r;
        self.draw_top(f, d, top_r);
        let sel = self.sel(d).to_owned();
        let cx = Cx {
            data: d,
            root: &self.root,
            sel: &sel,
        };
        if !d.loaded {
            f.render_widget(Paragraph::new("加载中…").style(dim()), body_r);
        } else if cx.root_node().is_none() {
            f.render_widget(
                Paragraph::new(format!("找不到任务 {}（删了或归档了？）", self.root))
                    .style(dim())
                    .wrap(Wrap { trim: false }),
                body_r,
            );
        } else if let Some(v) = self.views.get_mut(self.tab) {
            v.draw(f, body_r, &cx);
        }
        if let Some(o) = &self.overlay {
            draw_overlay(f, o, body_r);
        }
        if let Some(n) = &self.notice {
            f.render_widget(notice_paragraph(n), notice_r);
        }
        if let Some(rows) = prompt_rows {
            draw_prompt(f, rows, prompt_r);
        }
        let keys = if self.prompt.is_some() {
            "⏎ 确定  Esc 取消".to_owned()
        } else if self.overlay.is_some() {
            "↑↓ 滚动  空格 翻页  q 关".to_owned()
        } else {
            let mut hints = self
                .views
                .get(self.tab)
                .map(|v| v.hints(&cx))
                .unwrap_or_default();
            if self.views.len() > 1 {
                hints.push(format!("1–{} 切换", self.views.len()));
            }
            hints.join("  ")
        };
        f.render_widget(
            Paragraph::new(fit(&keys, keys_r.width as usize)).style(dim()),
            keys_r,
        );
    }

    fn draw_top(&mut self, f: &mut Frame<'_>, d: &Data, r: Rect) {
        let mut spans: Vec<Span<'static>> = Vec::new();
        let mut tabs = Vec::new();
        for (i, v) in self.views.iter().enumerate() {
            let label = format!(" {} {} ", i + 1, v.title());
            let style = if i == self.tab {
                Style::default()
                    .fg(Color::Cyan)
                    .add_modifier(Modifier::BOLD | Modifier::REVERSED)
            } else {
                dim()
            };
            tabs.push(Span::styled(label, style));
        }
        // Tabs go first: a long title is cut, never the tabs.
        self.tab_hits.clear();
        let mut col = 0usize;
        for s in &tabs {
            let w = s.content.width();
            self.tab_hits.push((
                r.x + u16::try_from(col).unwrap_or(u16::MAX),
                r.x + u16::try_from(col + w).unwrap_or(u16::MAX),
            ));
            col += w;
        }
        spans.extend(tabs);
        if let Some(root) = d.node(&self.root) {
            let right = progress_text(root);
            let offline = if d.loaded && !d.connected { 18 } else { 0 };
            let room = (r.width as usize).saturating_sub(col + 1 + right.width() + offline);
            let title = fit(&format!("{} {}", icon_of(d, root), root.title), room);
            spans.push(Span::raw(" "));
            spans.push(Span::styled(
                title,
                Style::default().add_modifier(Modifier::BOLD),
            ));
            spans.push(Span::styled(right, dim()));
        }
        if d.loaded && !d.connected {
            // Without this, data from before the daemon went away reads as live (#264).
            spans.push(Span::styled(
                " · 未连接 captaind",
                Style::default().fg(Color::Red),
            ));
        }
        f.render_widget(Paragraph::new(Line::from(spans)), r);
    }
}

/// The prompt's rows, the label bold, the cursor where the typing goes.
fn draw_prompt(
    f: &mut Frame<'_>,
    (rows, lead, (crow, ccol)): (Vec<String>, Vec<usize>, (usize, usize)),
    prompt_r: Rect,
) {
    // The rows around the cursor, when there are more than fit.
    let first = (crow + 1).saturating_sub(PROMPT_ROWS);
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let lines: Vec<Line<'_>> = rows
        .iter()
        .zip(&lead)
        .skip(first)
        .take(PROMPT_ROWS)
        .map(|(r, l)| {
            let cut = r
                .char_indices()
                .scan(0usize, |w, (i, c)| {
                    let at = *w;
                    *w += unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                    Some((i, at))
                })
                .find(|(_, at)| at >= l)
                .map_or(r.len(), |(i, _)| i);
            let (head, tail) = r.split_at(cut);
            Line::from(vec![
                Span::styled(head.to_owned(), bold),
                Span::raw(tail.to_owned()),
            ])
        })
        .collect();
    f.render_widget(Paragraph::new(lines), prompt_r);
    let y = prompt_r.y + u16::try_from(crow - first).unwrap_or(0);
    let x = prompt_r.x + u16::try_from(ccol).unwrap_or(0);
    f.set_cursor_position(Position::new(
        x.min(prompt_r.right().saturating_sub(1)),
        y.min(prompt_r.bottom().saturating_sub(1)),
    ));
}

fn draw_overlay(f: &mut Frame<'_>, o: &Overlay, r: Rect) {
    // The keys on the frame itself: the overlay hides the page's own hint row's meaning (#264).
    let block = Block::default()
        .borders(Borders::ALL)
        .title(format!(" {} ", o.title))
        .title_bottom(
            Line::styled(" ↑↓ 滚动  空格 翻页  g/G 首尾  Esc 关 ", dim()).right_aligned(),
        );
    let inner = block.inner(r);
    let lines: Vec<Line<'_>> = o
        .lines
        .iter()
        .skip(o.scroll)
        .take(inner.height as usize)
        .map(|l| {
            let style = if !o.diff {
                Style::default()
            } else if l.starts_with("@@") {
                Style::default().fg(Color::Cyan)
            } else if l.starts_with('+') && !l.starts_with("+++") {
                Style::default().fg(Color::Green)
            } else if l.starts_with('-') && !l.starts_with("---") {
                Style::default().fg(Color::Red)
            } else {
                Style::default()
            };
            Line::styled(l.as_str(), style)
        })
        .collect();
    f.render_widget(ratatui::widgets::Clear, r);
    f.render_widget(Paragraph::new(lines).block(block), r);
}

/// ` · ███░░ 1/3` for a node with children, empty otherwise.
#[must_use]
pub fn progress_text(n: &Node) -> String {
    const W: u32 = 5;
    let mut out = String::new();
    if n.badges.total > 0 {
        let done = (n.badges.done * W).div_ceil(n.badges.total.max(1)).min(W);
        out = format!(
            " · {}{} {}/{}",
            "█".repeat(done as usize),
            "░".repeat((W - done) as usize),
            n.badges.done,
            n.badges.total
        );
    }
    if n.badges.cost_usd > 0.0 {
        out.push_str(" · ");
        out.push_str(&tree::usd(n.badges.cost_usd, n.badges.cost_is_estimate));
    }
    out
}

#[must_use]
pub fn dim() -> Style {
    Style::default().fg(Color::DarkGray)
}

/// The tabs, in order. T2 and T3 add theirs here.
#[must_use]
pub fn default_views() -> Vec<Box<dyn View>> {
    vec![
        Box::new(tree::TreeView::default()),
        Box::new(plan::PlanTab::default()),
        Box::new(code::CodeView::default()),
        Box::new(report::ReportTab::default()),
    ]
}

// --- the host: terminal and daemon -----------------------------------------------------------

struct TermGuard;

impl Drop for TermGuard {
    fn drop(&mut self) {
        let _ = disable_raw_mode();
        let _ = execute!(
            std::io::stdout(),
            DisableMouseCapture,
            LeaveAlternateScreen,
            crossterm::cursor::Show
        );
    }
}

fn io_err(e: &std::io::Error) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, format!("terminal: {e}"))
}

type Waiting = (
    Option<String>,
    Option<(usize, String)>,
    Receiver<Result<Value, CaptainError>>,
);

/// Sorts raw mouse events, telling a double click from two clicks.
#[derive(Debug, Default)]
struct Clicks {
    last: Option<(u16, u16, Instant)>,
}

impl Clicks {
    fn sort(&mut self, m: MouseEvent) -> Option<Mouse> {
        Some(match m.kind {
            MouseEventKind::Down(MouseButton::Left) => {
                let now = Instant::now();
                let double = self.last.is_some_and(|(x, y, at)| {
                    x == m.column && y == m.row && now.duration_since(at) < DOUBLE_CLICK
                });
                self.last = if double {
                    None
                } else {
                    Some((m.column, m.row, now))
                };
                if double { Mouse::Double } else { Mouse::Click }
            }
            MouseEventKind::Down(MouseButton::Right) => Mouse::Right,
            MouseEventKind::ScrollDown => Mouse::WheelDown,
            MouseEventKind::ScrollUp => Mouse::WheelUp,
            _ => return None,
        })
    }
}

pub fn run(env: Env, root: String, select: Option<String>) -> Result<i32, CaptainError> {
    let mux = env.get("CAPTAIN_MUX_SOCKET").map(PathBuf::from);
    // Comments, plans and verdicts are published as `task` events: the store's own topics carry
    // them, and Data::bumps counts every event for views that fetch their own data.
    let sel_env = env.clone();
    let store = Store::start(env);
    enable_raw_mode().map_err(|e| io_err(&e))?;
    let _guard = TermGuard;
    execute!(
        std::io::stdout(),
        EnterAlternateScreen,
        EnableMouseCapture,
        crossterm::cursor::Hide
    )
    .map_err(|e| io_err(&e))?;
    let mut term =
        Terminal::new(CrosstermBackend::new(std::io::stdout())).map_err(|e| io_err(&e))?;
    let mut page = Page::new(root);
    page.select(select);
    let mut data = Data::default();
    let mut host = Host {
        store,
        mux,
        waiting: Vec::new(),
    };
    let mut clicks = Clicks::default();
    // The agent pane next to the page shows the selected node's terminal (T3).
    let mut pointed = String::new();
    let mut dirty = true;
    let mut shown: Option<Notice> = None;
    let mut shown_at = Instant::now();
    loop {
        let mut outs = Vec::new();
        let mut fresh = false;
        while let Ok(d) = host.store.updates.try_recv() {
            data = d;
            fresh = true;
        }
        if fresh {
            outs.extend(page.changed(&data));
            dirty = true;
        }
        dirty |= host.poll(&mut page, &data, &mut outs);
        if page.notice != shown {
            shown.clone_from(&page.notice);
            shown_at = Instant::now();
        } else if page.notice.as_ref().is_some_and(|n| !n.error) && shown_at.elapsed() >= NOTICE_FOR
        {
            page.notice = None;
            shown = None;
            dirty = true;
        }
        for o in outs {
            if host.exec(o, &mut page, &data) {
                return Ok(0);
            }
        }
        if page.sel(&data) != pointed {
            page.sel(&data).clone_into(&mut pointed);
            super::follow::point_at(&sel_env, &page.root, &pointed);
        }
        if dirty {
            term.draw(|f| page.draw(f, &data)).map_err(|e| io_err(&e))?;
            dirty = false;
        }
        if !event::poll(Duration::from_millis(50)).map_err(|e| io_err(&e))? {
            continue;
        }
        let new = match event::read().map_err(|e| io_err(&e))? {
            Event::Key(k) if k.kind != KeyEventKind::Release => page.key(&k, &data),
            Event::Mouse(m) => clicks
                .sort(m)
                .map(|kind| page.mouse(kind, m.column, m.row, &data))
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        dirty = true;
        for o in new {
            if host.exec(o, &mut page, &data) {
                return Ok(0);
            }
        }
    }
}

/// Carries out what the page asks: calls to the daemon, windows and focus through the mux.
#[derive(Debug)]
struct Host {
    store: Store,
    mux: Option<PathBuf>,
    waiting: Vec<Waiting>,
}

impl Host {
    /// Hands finished calls to the page. True when any finished.
    fn poll(&mut self, page: &mut Page, d: &Data, outs: &mut Vec<Out>) -> bool {
        let mut done = Vec::new();
        self.waiting
            .retain(|(label, reply, rx)| match rx.try_recv() {
                Ok(r) => {
                    done.push((label.clone(), reply.clone(), r));
                    false
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => true,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => false,
            });
        let any = !done.is_empty();
        for (label, reply, r) in done {
            match (&label, &r) {
                // The view that asked for the answer says what happened.
                _ if reply.is_some() => {}
                (Some(l), Ok(_)) => {
                    page.notice = Some(Notice {
                        lines: vec![format!("{l}：好了")],
                        error: false,
                    });
                }
                (Some(l), Err(e)) => {
                    page.notice = Some(Notice {
                        lines: error_lines(l, e),
                        error: true,
                    });
                }
                (None, Err(e)) => {
                    page.notice = Some(Notice {
                        lines: error_lines("读取", e),
                        error: true,
                    });
                }
                (None, Ok(_)) => {}
            }
            if let Some((view, tag)) = reply {
                outs.extend(page.reply(view, &tag, r, d));
            }
        }
        any
    }

    /// True when the panel should exit.
    fn exec(&mut self, o: Out, page: &mut Page, d: &Data) -> bool {
        let failed = match o {
            Out::Quit => return true,
            Out::Call {
                label,
                method,
                params,
                confirmed,
                dry_run,
                reply,
            } => match self.store.call(
                method,
                &params,
                &CallOptions {
                    dry_run,
                    ..call_options(confirmed)
                },
            ) {
                Ok(rx) => {
                    self.waiting.push((label, reply, rx));
                    None
                }
                // A fetch has no label; its method name means nothing to the person (#264).
                Err(e) => Some(error_lines(label.as_deref().unwrap_or("读取"), &e)),
            },
            Out::OpenElsewhere { root, select } => match &self.mux {
                Some(sock) => {
                    let title = d.node(&root).map_or(root.as_str(), |n| n.title.as_str());
                    crate::local::tui::open_task_window(sock, &root, title, select.as_deref())
                        .err()
                        .map(|e| vec![format!("打不开任务窗口：{e}")])
                }
                None => Some(vec![
                    "单独运行时没有别的窗口可开（在 capi tui 里才行）。".into(),
                ]),
            },
            Out::FocusAgent => match &self.mux {
                Some(sock) => crate::local::tui::focus_agent(sock, &page.root)
                    .err()
                    .map(|e| vec![format!("切不到 agent 终端：{e}")]),
                None => Some(vec![
                    "单独运行时没有 agent 终端（在 capi tui 里才行）。".into(),
                ]),
            },
        };
        if let Some(lines) = failed {
            page.notice = Some(Notice { lines, error: true });
        }
        false
    }
}

#[cfg(test)]
pub mod testing {
    //! Helpers for view tests: a page's screen as text, keys from strings.

    use super::*;
    use ratatui::backend::TestBackend;

    #[must_use]
    pub fn key(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    #[must_use]
    pub fn code(c: KeyCode) -> KeyEvent {
        KeyEvent::new(c, KeyModifiers::NONE)
    }

    /// Draws `draw` on a `w`×`h` test terminal and returns the text, wide glyphs counted once.
    pub fn screen(w: u16, h: u16, draw: impl FnOnce(&mut Frame<'_>)) -> String {
        let Ok(mut term) = Terminal::new(TestBackend::new(w, h));
        let _ = term.draw(draw);
        let buf = term.backend().buffer().clone();
        (0..h)
            .map(|y| {
                let mut line = String::new();
                let mut x = 0;
                while x < w {
                    let sym = buf[(x, y)].symbol();
                    line.push_str(sym);
                    x += u16::try_from(sym.width().max(1)).unwrap_or(1);
                }
                line.trim_end().to_owned()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::testing::{code, key, screen};
    use super::*;
    use crate::panel::model::{Badges, Node};
    use serde_json::json;

    pub fn data() -> Data {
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
        root.child_count = 2;
        Data {
            nodes: vec![
                root,
                n("t_2", Some("t_1"), "写文章"),
                n("t_3", Some("t_1"), "配域名"),
                n("t_9", None, "别的任务"),
            ],
            loaded: true,
            connected: true,
            ..Data::default()
        }
    }

    /// A view that records what the frame hands it.
    #[derive(Debug, Default)]
    struct Probe {
        name: &'static str,
        replies: Vec<(String, Result<Value, String>)>,
        prompted: Vec<(String, String)>,
        changed: usize,
    }

    impl View for Probe {
        fn title(&self) -> &'static str {
            self.name
        }
        fn draw(&mut self, f: &mut Frame<'_>, area: Rect, cx: &Cx<'_>) {
            f.render_widget(
                Paragraph::new(format!("{} sel={}", self.name, cx.sel)),
                area,
            );
        }
        fn key(&mut self, k: &KeyEvent, _cx: &Cx<'_>) -> Effect {
            match k.code {
                KeyCode::Char('r') => Effect::Prompt {
                    label: "改名".into(),
                    tag: "rename".into(),
                    initial: "旧".into(),
                },
                KeyCode::Char('f') => Effect::Fetch {
                    tag: "doc".into(),
                    method: "plan.get",
                    params: json!({"id": "t_1"}),
                },
                KeyCode::Char('s') => Effect::Select("t_3".into()),
                KeyCode::Char('x') => Effect::Select("t_9".into()),
                _ => Effect::None,
            }
        }
        fn hints(&self, _cx: &Cx<'_>) -> Vec<String> {
            vec![format!("r 改名({})", self.name)]
        }
        fn changed(&mut self, _cx: &Cx<'_>) -> Effect {
            self.changed += 1;
            Effect::None
        }
        fn reply(&mut self, tag: &str, r: Result<Value, CaptainError>, _cx: &Cx<'_>) -> Effect {
            self.replies
                .push((tag.into(), r.map_err(|e| e.body.message)));
            Effect::None
        }
        fn prompted(&mut self, tag: &str, text: String, _cx: &Cx<'_>) -> Effect {
            self.prompted.push((tag.into(), text));
            Effect::None
        }
    }

    fn probe_page() -> Page {
        Page::with_views(
            "t_1".into(),
            vec![
                Box::new(Probe {
                    name: "任务",
                    ..Probe::default()
                }),
                Box::new(Probe {
                    name: "plan",
                    ..Probe::default()
                }),
            ],
        )
    }

    #[test]
    fn top_bar_shows_tabs_title_and_progress_and_digits_switch() {
        let d = data();
        let mut p = probe_page();
        let out = screen(60, 6, |f| p.draw(f, &d));
        let top = out.lines().next().unwrap_or("");
        assert!(top.starts_with(" 1 任务  2 plan "), "{top}");
        assert!(top.contains("上线个人博客"), "{top}");
        assert!(top.contains("1/3"), "{top}");
        assert!(out.contains("任务 sel=t_1"), "{out}");
        assert!(out.contains("r 改名(任务)  1–2 切换"), "{out}");
        p.key(&key('2'), &d);
        assert_eq!(p.tab, 1);
        let out = screen(60, 6, |f| p.draw(f, &d));
        assert!(out.contains("plan sel=t_1"), "{out}");
        // Clicking a tab label switches too.
        p.mouse(Mouse::Click, 2, 0, &d);
        assert_eq!(p.tab, 0);
    }

    #[test]
    fn selection_stays_in_the_tree_and_is_shared() {
        let d = data();
        let mut p = probe_page();
        p.key(&key('s'), &d);
        assert_eq!(p.sel(&d), "t_3");
        p.key(&key('2'), &d);
        assert!(screen(40, 5, |f| p.draw(f, &d)).contains("plan sel=t_3"));
        // A node of another tree is never selected.
        p.key(&key('x'), &d);
        assert_eq!(p.sel(&d), "t_1");
    }

    #[test]
    fn prompt_hands_its_text_to_the_view_that_asked() {
        let d = data();
        let mut p = probe_page();
        p.key(&key('2'), &d);
        p.key(&key('r'), &d);
        // Digits are text while the prompt is open.
        p.key(&key('1'), &d);
        p.key(&code(KeyCode::Backspace), &d);
        p.key(&code(KeyCode::Backspace), &d);
        for c in "新名字".chars() {
            p.key(&key(c), &d);
        }
        let out = screen(40, 6, |f| p.draw(f, &d));
        assert!(out.contains("改名：新名字"), "{out}");
        assert!(out.contains("⏎ 确定  Esc 取消"), "{out}");
        p.key(&code(KeyCode::Enter), &d);
        assert_eq!(p.tab, 1);
        let s = format!("{:?}", p.views[1]);
        assert!(s.contains("(\"rename\", \"新名字\")"), "{s}");
    }

    #[test]
    fn fetch_answers_go_back_to_the_view() {
        let d = data();
        let mut p = probe_page();
        let out = p.key(&key('f'), &d);
        let [
            Out::Call {
                label: None,
                method: "plan.get",
                reply: Some((0, tag)),
                ..
            },
        ] = out.as_slice()
        else {
            panic!("{out:?}")
        };
        p.reply(0, tag, Ok(json!({"ok": 1})), &d);
        let s = format!("{:?}", p.views[0]);
        assert!(s.contains("\"doc\""), "{s}");
    }

    #[test]
    fn changes_reach_every_view_and_esc_clears_notices() {
        let d = data();
        let mut p = probe_page();
        p.changed(&d);
        assert_eq!(format!("{:?}", p.views).matches("changed: 1").count(), 2);
        p.notice = Some(Notice {
            lines: vec!["x".into()],
            error: true,
        });
        p.key(&code(KeyCode::Esc), &d);
        assert_eq!(p.notice, None);
    }

    #[test]
    fn missing_root_says_so() {
        let d = data();
        let mut p = Page::new("t_404".into());
        assert!(screen(50, 5, |f| p.draw(f, &d)).contains("找不到任务 t_404"));
    }

    #[test]
    fn progress_bar_rounds_up() {
        let d = data();
        assert_eq!(progress_text(&d.nodes[0]), " · ██░░░ 1/3");
        assert_eq!(progress_text(&d.nodes[1]), "");
    }
}

fn notice_paragraph(n: &Notice) -> Paragraph<'_> {
    let style = Style::default().fg(if n.error { Color::Red } else { Color::Green });
    Paragraph::new(
        n.lines
            .iter()
            .map(|l| Line::raw(l.as_str()))
            .collect::<Vec<_>>(),
    )
    .style(style)
    .wrap(Wrap { trim: false })
    .block(Block::default().borders(Borders::TOP))
}
