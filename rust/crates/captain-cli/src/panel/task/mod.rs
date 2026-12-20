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
pub mod askview;
pub mod code;
pub mod comments;
pub mod editor;
pub mod markdown;
pub mod plan;
pub mod plandata;
pub mod planfetch;
pub mod report;
pub mod review;
pub mod ship;
pub mod tree;
pub mod trial;

mod host;
mod page;
#[cfg(test)]
pub mod testing;
#[cfg(test)]
mod tests;

pub use host::run;

use std::time::Duration;

use captain_protocol::CaptainError;
use crossterm::event::KeyEvent;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Style};
use ratatui::text::Line;
use ratatui::widgets::{Block, Borders, Paragraph, Wrap};
use serde_json::Value;

use super::buttons::{Bar, Button};
use super::model::{Data, Node};
use super::sidebar::Notice;

/// Rows a long prompt input may take before it scrolls.
const PROMPT_ROWS: usize = 4;

/// How long a success notice stays; errors stay until Esc.
const NOTICE_FOR: Duration = Duration::from_secs(5);
/// Two clicks on the same cell within this are a double click.
pub(in crate::panel) const DOUBLE_CLICK: Duration = Duration::from_millis(400);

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
    /// Show the tab with this title and hand it a command (the tree menu's Eval item opens the
    /// trial tab's preset chooser).
    Open {
        tab: &'static str,
        cmd: String,
    },
    /// Open `text` in the person's `$VISUAL`/`$EDITOR`; [`View::reply`] gets what was saved, as
    /// a JSON string, under `tag`.
    Edit {
        tag: String,
        text: String,
    },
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
    /// Clickable buttons for the bar above the hints; a click sends the button's key to [`View::key`].
    fn buttons(&self, _cx: &Cx<'_>) -> Vec<Button> {
        Vec::new()
    }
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
    /// A run the agent pane under the page should show instead of the selected node's (the
    /// trial tab's cursor variant). Asked of the shown tab only.
    fn agent_run(&self, _cx: &Cx<'_>) -> Option<String> {
        None
    }
    /// A command sent by another tab through [`Effect::Open`].
    fn command(&mut self, _cmd: &str, _cx: &Cx<'_>) -> Effect {
        Effect::None
    }
    /// The frame took input the view never saw (Esc that only cleared a notice, another tab, a
    /// prompt or overlay): drop any half-done press-twice action (#247). A lone second press
    /// later must only ask again.
    fn disarm(&mut self) {}
    /// Nothing open that Esc would close (a menu, a mark, a chooser, inline typing): Esc on the
    /// page then goes Home (Luke 12/20: ^b to get home was too hard). The plan tab keeps its own
    /// Esc (back to the tree tab), so a second Esc there goes Home.
    fn idle(&self) -> bool {
        true
    }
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
    /// The top bar's 🏠 button, from the last draw.
    home_hit: (u16, u16),
    body: Rect,
    /// The button bar of the last draw.
    bar: Bar,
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
    /// Show Home (the sidebar and Captain).
    Home,
    Edit {
        reply: (usize, String),
        text: String,
    },
    Quit,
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
        Box::new(trial::TrialTab::default()),
    ]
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
