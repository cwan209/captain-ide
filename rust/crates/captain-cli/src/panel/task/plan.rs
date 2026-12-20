//! Task page tab 2, the plan (TS TUI `drawPlanTab`/`planTabKey`, #162/#164): PLAN.md on the left,
//! rendered or as written (`s`), with comment threads under their lines; the plan tree on the right
//! with plan-time facts only. `c` comments on a line, a `v` selection or a tree node, `r` replies,
//! `x` resolves or reopens, `y` twice approves the draft part. Keys that edit the tree (o/E/s/+/d/M/b,
//! `m`) are the frame's (T1): they come back as [`PlanEffect::Unhandled`] with the selected node.

use std::time::{Duration, Instant};

use crossterm::event::KeyCode;
use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Borders, Paragraph};
use serde_json::{Value, json};

use super::comments::{PlanRow, Quote, Tone, truncate, with_comments};
use super::markdown::{MdStyle, render_markdown, render_source, text_width};
use super::plandata::{PlanData, PlanNode, plan_facts, plan_icon};
use super::review::{Card, CardEffect};
use super::{Cx, Effect, Mouse, View};
use crate::panel::buttons::Button;
use captain_protocol::{CaptainError, ErrorCode};
use crossterm::event::KeyEvent;
use std::collections::HashMap;

const ACCENT: Color = Color::Rgb(0xE8, 0xA8, 0x4C);
const DIM: Color = Color::Rgb(0x8B, 0x93, 0x9E);
const FAINT: Color = Color::Rgb(0x55, 0x5C, 0x66);
const CURSOR_BG: Color = Color::Rgb(0x1C, 0x20, 0x27);
const PICKED_BG: Color = Color::Rgb(0x26, 0x3A, 0x55);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Focus {
    #[default]
    Md,
    Tree,
}

/// What the one-line input is for; its text goes to [`PlanView::submit`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PromptFor {
    Comment(Quote),
    NodeComment(String),
    Reply(String),
    SendBack(String),
}

/// What a key asks of the frame.
#[derive(Debug, Clone, PartialEq)]
pub enum PlanEffect {
    None,
    Flash {
        text: String,
        error: bool,
    },
    /// Send this call; `ok` is the notice on success. `approve` marks a `plan.approve`, whose
    /// refusal reads through [`super::review::refusal`].
    Call {
        label: String,
        ok: String,
        method: &'static str,
        params: Value,
    },
    /// Open the one-line input with this label.
    Prompt {
        label: String,
        purpose: PromptFor,
    },
    /// Esc with nothing to drop: back to tab 1.
    Back,
    /// Not a plan key: the frame's (tree editing, menu, Needs you), on this node.
    Unhandled {
        node: Option<String>,
        key: KeyCode,
    },
}

impl From<CardEffect> for PlanEffect {
    fn from(c: CardEffect) -> Self {
        match c {
            CardEffect::None | CardEffect::OpenPlan => Self::None,
            CardEffect::Flash { text, error } => Self::Flash { text, error },
            CardEffect::Call {
                label,
                ok,
                method,
                params,
            } => Self::Call {
                label,
                ok,
                method,
                params,
            },
            CardEffect::AskNote { ask_id, label } => Self::Prompt {
                label,
                purpose: PromptFor::SendBack(ask_id),
            },
        }
    }
}

#[derive(Debug, Default)]
pub struct PlanView {
    pub focus: Focus,
    pub source: bool,
    cursor: usize,
    scroll: usize,
    /// Where a `v` selection started.
    sel: Option<usize>,
    tree_sel: Option<String>,
    approve_armed: Option<Armed>,
    card: Card,
    /// The document as last drawn, for keys that act on a row.
    rows: Vec<PlanRow>,
    page: usize,
    md_area: Rect,
    tree_hits: Vec<(u16, String)>,
}

/// How long a first `y` waits for the second (#247): a `y` long after is a new first press.
const ARMED_FOR: Duration = Duration::from_secs(5);

/// A first `y`: on which tree, when, and what the person saw then. A second `y` approves only
/// that: if the tree or its comments changed meanwhile (Captain editing it), it asks again.
#[derive(Debug, Clone)]
struct Armed {
    root: String,
    at: Instant,
    seen: Seen,
}

/// What approving would be over: every node's version and phase, and the threads' states.
type Seen = (Vec<(String, u64, String)>, Vec<(String, String, usize)>);

fn seen(d: &PlanData) -> Seen {
    (
        d.live()
            .map(|n| (n.id.clone(), n.version, n.phase.clone()))
            .collect(),
        d.threads
            .iter()
            .map(|t| (t.id.clone(), t.state.clone(), t.comments.len()))
            .collect(),
    )
}

/// Draft leaves `plan.approve` would refuse for a missing brief or acceptance criteria, said up
/// front with where to fill them in (#248), instead of a refusal after the second `y`.
fn missing(d: &PlanData) -> Option<String> {
    let live: Vec<&PlanNode> = d.live().filter(|n| n.intent != "cancelled").collect();
    let parents: std::collections::HashSet<&str> =
        live.iter().filter_map(|n| n.parent_id.as_deref()).collect();
    let mut parts = Vec::new();
    for n in &live {
        if n.phase != "draft" || parents.contains(n.id.as_str()) {
            continue;
        }
        let what: Vec<&str> = [
            (n.brief.trim().is_empty(), "brief"),
            (n.acceptance.trim().is_empty(), "完成条件"),
        ]
        .into_iter()
        .filter_map(|(lacks, w)| lacks.then_some(w))
        .collect();
        if !what.is_empty() {
            parts.push(format!("「{}」缺{}", n.title, what.join("和")));
        }
    }
    (!parts.is_empty()).then(|| {
        format!(
            "批准前要补上：{}。到 1 任务页选中它，m → 改验收标准… / 改 brief…",
            parts.join("；")
        )
    })
}

/// The document's width on a pane this wide: the left panel, inside its border.
#[must_use]
pub fn doc_width(cols: u16) -> u16 {
    cols.saturating_sub(tree_width(cols)).saturating_sub(4)
}

fn tree_width(cols: u16) -> u16 {
    (cols * 42 / 100).clamp(36, 70).min(cols / 2)
}

/// A bar beside the cursor's row (bright) or a commented one (accent).
fn margin_mark(frame: &mut Frame<'_>, x: u16, y: u16, cursor: bool) {
    let (mark, style) = if cursor {
        (
            "▌",
            Style::default()
                .fg(Color::Yellow)
                .add_modifier(Modifier::BOLD),
        )
    } else {
        ("▌", Style::default().fg(ACCENT))
    };
    frame.render_widget(
        Paragraph::new(mark).style(style),
        Rect {
            x,
            y,
            width: 1,
            height: 1,
        },
    );
}

pub(crate) fn md_style(s: MdStyle) -> Style {
    let st = Style::default();
    match s {
        MdStyle::H1 => st.fg(ACCENT).add_modifier(Modifier::BOLD),
        MdStyle::H2 => st.fg(Color::White).add_modifier(Modifier::BOLD),
        MdStyle::H3 | MdStyle::Bold => st.add_modifier(Modifier::BOLD),
        MdStyle::Text => st,
        MdStyle::Italic => st.fg(DIM).add_modifier(Modifier::ITALIC),
        MdStyle::Code | MdStyle::Bullet => st.fg(ACCENT),
        MdStyle::Fence | MdStyle::Rule | MdStyle::Gutter => st.fg(FAINT),
        MdStyle::Link => st.add_modifier(Modifier::UNDERLINED),
        MdStyle::Quote => st.fg(DIM),
    }
}

const fn tone_style(t: Tone) -> Style {
    match t {
        // A comment whose quote is gone reads like a heading's accent, not an alarm.
        Tone::Head | Tone::Orphan => Style::new().fg(ACCENT),
        Tone::Body => Style::new(),
        Tone::Done => Style::new().fg(FAINT),
    }
}

fn panel(title: &str, focused: bool, hint: &str) -> Block<'static> {
    let border = if focused { ACCENT } else { FAINT };
    Block::default()
        .borders(Borders::ALL)
        .border_style(Style::default().fg(border))
        .title(Span::styled(
            format!(" {title} "),
            Style::default()
                .fg(if focused { ACCENT } else { DIM })
                .add_modifier(Modifier::BOLD),
        ))
        .title_bottom(
            Line::from(Span::styled(format!(" {hint} "), Style::default().fg(DIM))).right_aligned(),
        )
}

impl PlanView {
    /// The rows of the document at `width`, with the comment threads (#164).
    #[must_use]
    pub fn doc_rows(&self, d: &PlanData, width: usize) -> Vec<PlanRow> {
        let Some(doc) = &d.doc else {
            return Vec::new();
        };
        let md = if self.source {
            render_source(&doc.markdown, width)
        } else {
            render_markdown(&doc.markdown, width)
        };
        with_comments(d, doc, &md, width)
    }

    /// Take the page's selection (shared by every tab).
    pub fn follow(&mut self, sel: &str) {
        self.tree_sel = Some(sel.to_owned());
    }

    /// The node the plan tree has selected now.
    #[must_use]
    pub fn tree_sel(&self) -> Option<&str> {
        self.tree_sel.as_deref()
    }

    /// The selected tree node: kept by id across refreshes, else the root.
    #[must_use]
    pub fn selected<'a>(&self, d: &'a PlanData) -> Option<&'a super::plandata::PlanNode> {
        self.tree_sel
            .as_deref()
            .and_then(|id| d.live().find(|n| n.id == id))
            .or_else(|| d.root())
    }

    /// The key hint for the bottom line (§9 #7: keys stay on screen).
    #[must_use]
    pub fn hint(&self) -> &'static str {
        match (self.focus, self.sel.is_some()) {
            (Focus::Md, true) => " j/k 扩选 · c 评论选中的行 · esc 取消选择",
            (Focus::Md, false) => {
                " j/k 移动 · v 选行 · c 评论 · r 回复 · x 解决/重开 · s 源码↔渲染 · K 检查拆分 · tab 计划树 · y×2 批准 · 1 任务页"
            }
            (Focus::Tree, _) => {
                " j/k 选 · c 评论节点 · p×2 选方案 · K 检查拆分 · o 模型 · E effort · s 大小 · + 子任务 · d×2 删 · M 移动 · b 依赖 · tab 文档"
            }
        }
    }

    pub fn draw(&mut self, f: &mut Frame<'_>, r: Rect, d: &PlanData) {
        let tw = tree_width(r.width);
        let md_r = Rect {
            width: r.width.saturating_sub(tw),
            ..r
        };
        let tree_r = Rect {
            x: r.x + md_r.width,
            width: tw,
            ..r
        };
        self.draw_doc(f, md_r, d);
        self.draw_tree(f, tree_r, d);
    }

    fn draw_doc(&mut self, frame: &mut Frame<'_>, outer: Rect, d: &PlanData) {
        let focused = self.focus == Focus::Md;
        let block = panel(
            "PLAN.md",
            focused,
            if self.source { "s 渲染" } else { "s 源码" },
        );
        // One column of padding on each side: open threads mark the left one, like a margin note.
        let inner = block.inner(outer);
        frame.render_widget(block, outer);
        let area = Rect {
            x: inner.x + 1,
            width: inner.width.saturating_sub(2),
            ..inner
        };
        self.md_area = area;
        self.page = usize::from(area.height.max(1));
        if d.doc.is_none() {
            let msg = d
                .error
                .as_deref()
                .map_or_else(|| "读取中…".to_owned(), |e| format!("读不到计划：{e}"));
            frame.render_widget(Paragraph::new(msg).style(Style::default().fg(DIM)), area);
            return;
        }
        self.rows = self.doc_rows(d, usize::from(area.width));
        let rows_h = usize::from(area.height);
        let total = self.rows.len();
        self.cursor = self.cursor.min(total.saturating_sub(1));
        self.scroll = self.scroll.min(total.saturating_sub(rows_h));
        if self.cursor < self.scroll {
            self.scroll = self.cursor;
        }
        if self.cursor >= self.scroll + rows_h {
            self.scroll = self.cursor + 1 - rows_h;
        }
        let (lo, hi) = self.sel_range();
        for (i, row) in self.rows.iter().enumerate().skip(self.scroll).take(rows_h) {
            let y = area.y + u16::try_from(i - self.scroll).unwrap_or(0);
            let picked = focused && self.sel.is_some() && (lo..=hi).contains(&i);
            let bg = if picked {
                Some(PICKED_BG)
            } else if focused && i == self.cursor {
                Some(CURSOR_BG)
            } else {
                None
            };
            let with_bg = |s: Style| bg.map_or(s, |b| s.bg(b));
            let line = match row {
                PlanRow::Comment { text, tone, .. } => {
                    Line::from(Span::styled(text.clone(), with_bg(tone_style(*tone))))
                }
                PlanRow::Md {
                    segs, commented, ..
                } => {
                    // The cursor's row gets a mark in the margin: the faint background alone
                    // hardly showed which line `c` would comment on (#308).
                    let cursor = focused && i == self.cursor && self.sel.is_none();
                    if cursor || *commented {
                        margin_mark(frame, area.x - 1, y, cursor);
                    }
                    Line::from(
                        segs.iter()
                            .map(|s| Span::styled(s.text.clone(), with_bg(md_style(s.style))))
                            .collect::<Vec<_>>(),
                    )
                }
            };
            let row_r = Rect {
                y,
                height: 1,
                ..area
            };
            let mut p = Paragraph::new(line);
            if let Some(b) = bg {
                p = p.style(Style::default().bg(b));
            }
            frame.render_widget(p, row_r);
        }
        if total > rows_h {
            let pos = format!(" {}/{} ", (self.scroll + rows_h).min(total), total);
            let w = u16::try_from(text_width(&pos)).unwrap_or(0);
            let at = Rect {
                x: (outer.x + outer.width).saturating_sub(w + 2),
                y: outer.y + outer.height.saturating_sub(1),
                width: w,
                height: 1,
            };
            frame.render_widget(Paragraph::new(pos).style(Style::default().fg(DIM)), at);
        }
    }

    fn draw_tree(&mut self, f: &mut Frame<'_>, r: Rect, d: &PlanData) {
        let focused = self.focus == Focus::Tree;
        let block = panel("计划树", focused, "tab 换区");
        let area = block.inner(r);
        f.render_widget(block, r);
        let sel = self.selected(d).map(|n| n.id.clone());
        let mut lines: Vec<Line<'static>> = Vec::new();
        self.tree_hits.clear();
        let w = usize::from(area.width);
        for n in d.ordered() {
            let pad = "  ".repeat(d.depth(&n.id));
            let open = d.open_on(&n.id);
            let badge = if open > 0 {
                format!("💬{open} ")
            } else {
                String::new()
            };
            let title = truncate(&format!("{pad}{} {badge}{}", plan_icon(n), n.title), w);
            let on = focused && sel.as_deref() == Some(n.id.as_str());
            let mut st = Style::default();
            if on {
                st = st.bg(PICKED_BG).add_modifier(Modifier::BOLD);
            }
            self.tree_hits.push((
                area.y + u16::try_from(lines.len()).unwrap_or(u16::MAX),
                n.id.clone(),
            ));
            lines.push(Line::from(Span::styled(title, st)));
            let facts = plan_facts(n);
            if !facts.is_empty() {
                let critical = n.on_critical_path && n.parent_id.is_some();
                let st = if critical {
                    Style::default().add_modifier(Modifier::BOLD)
                } else {
                    Style::default().fg(DIM)
                };
                lines.push(Line::from(Span::styled(
                    truncate(&format!("{pad}   {facts}"), w),
                    st,
                )));
            }
        }
        // Keep the selected node on screen.
        let at = sel
            .as_deref()
            .and_then(|s| self.tree_hits.iter().position(|(_, id)| id == s))
            .and_then(|i| self.tree_hits.get(i))
            .map_or(0, |(y, _)| usize::from(y.saturating_sub(area.y)));
        let skip = (at + 2).saturating_sub(usize::from(area.height));
        let skip_u16 = u16::try_from(skip).unwrap_or(0);
        for h in &mut self.tree_hits {
            h.0 = h.0.saturating_sub(skip_u16);
        }
        f.render_widget(Paragraph::new(lines).scroll((skip_u16, 0)), area);
    }

    fn sel_range(&self) -> (usize, usize) {
        let a = self.sel.unwrap_or(self.cursor);
        (a.min(self.cursor), a.max(self.cursor))
    }

    /// Mouse: a click picks a document row or a tree node. True when it hit one.
    pub fn click(&mut self, x: u16, y: u16) -> bool {
        let a = self.md_area;
        if x + 1 >= a.x && x < a.x + a.width + 1 && y >= a.y && y < a.y + a.height {
            self.focus = Focus::Md;
            self.cursor = self.scroll + usize::from(y - a.y);
            return true;
        }
        if let Some((_, id)) = self.tree_hits.iter().find(|(hy, _)| *hy == y) {
            self.focus = Focus::Tree;
            self.tree_sel = Some(id.clone());
            return true;
        }
        false
    }

    pub fn wheel(&mut self, down: bool) {
        self.cursor = if down {
            self.cursor + 3
        } else {
            self.cursor.saturating_sub(3)
        };
    }

    /// Opened from tab 1 or the Links 计划 row: start at the top of the document.
    pub fn reset(&mut self) {
        self.focus = Focus::Md;
        self.cursor = 0;
        self.scroll = 0;
        self.sel = None;
    }

    pub fn key(&mut self, d: &PlanData, key: KeyCode) -> PlanEffect {
        if key != KeyCode::Char('y') {
            self.approve_armed = None;
        }
        match key {
            KeyCode::Tab => {
                self.focus = if self.focus == Focus::Md {
                    Focus::Tree
                } else {
                    Focus::Md
                };
                return PlanEffect::None;
            }
            KeyCode::Esc if self.sel.is_some() => {
                self.sel = None;
                return PlanEffect::None;
            }
            KeyCode::Esc => return PlanEffect::Back,
            KeyCode::Char('y') => return self.approve(d),
            KeyCode::Char('K') => return self.check(d),
            _ => {}
        }
        match self.focus {
            Focus::Md => self.doc_key(d, key),
            Focus::Tree => self.tree_key(d, key),
        }
    }

    /// Input this view did not see (#247): the next `y` only asks again.
    pub fn disarm(&mut self) {
        self.approve_armed = None;
        self.card.disarm();
    }

    /// `y` twice in a row: approve the tree's draft part as it stands. Twice, because unlike the
    /// review card nothing on this page asked for a decision; and it says what it approves over.
    /// The second press counts only within a few seconds and while the plan is as it was shown.
    fn approve(&mut self, d: &PlanData) -> PlanEffect {
        let Some(root) = d.root() else {
            return PlanEffect::None;
        };
        let armed = self.approve_armed.take();
        if !d.has_drafts() {
            return PlanEffect::Flash {
                text: "这棵树没有草稿要批准".into(),
                error: true,
            };
        }
        if let Some(text) = missing(d) {
            return PlanEffect::Flash { text, error: true };
        }
        let now = seen(d);
        let changed = match armed {
            Some(a) if a.root == root.id && a.at.elapsed() < ARMED_FOR => {
                if a.seen == now {
                    return super::review::approve(root).into();
                }
                true
            }
            _ => false,
        };
        self.approve_armed = Some(Armed {
            root: root.id.clone(),
            at: Instant::now(),
            seen: now,
        });
        let open = d.open_threads();
        let again = if open > 0 {
            format!(
                "还有 {open} 条评论没解决。再按一次 y 照样批准「{}」的计划",
                root.title
            )
        } else {
            format!("再按一次 y 批准「{}」的计划，开始按计划跑", root.title)
        };
        let text = if changed {
            format!("计划刚改过。{again}")
        } else {
            again
        };
        PlanEffect::Flash {
            text,
            error: open > 0 || changed,
        }
    }

    /// `K` (#109): a reviewer checks the split under the selected node, or its parent when it has
    /// no subtasks. Findings arrive as comments; nothing in the tree changes.
    fn check(&self, d: &PlanData) -> PlanEffect {
        let Some(sel) = self.selected(d) else {
            return PlanEffect::None;
        };
        let target = if sel.child_count > 0 || sel.parent_id.is_none() {
            sel
        } else {
            sel.parent_id
                .as_deref()
                .and_then(|p| d.node(p))
                .unwrap_or(sel)
        };
        PlanEffect::Call {
            label: "检查拆分".into(),
            ok: format!(
                "已请 reviewer 检查「{}」的拆分，意见会挂到各节点上",
                target.title
            ),
            method: "plan.check",
            params: json!({"id": target.id}),
        }
    }

    fn doc_key(&mut self, d: &PlanData, key: KeyCode) -> PlanEffect {
        let page = self.page.max(1);
        let step: Option<isize> = match key {
            KeyCode::Char('j') | KeyCode::Down => Some(1),
            KeyCode::Char('k') | KeyCode::Up => Some(-1),
            KeyCode::Char(' ') | KeyCode::PageDown => isize::try_from(page).ok(),
            KeyCode::PageUp => isize::try_from(page).ok().map(|p| -p),
            _ => None,
        };
        if let Some(s) = step {
            self.cursor = self
                .cursor
                .saturating_add_signed(s)
                .min(self.rows.len().saturating_sub(1));
            if s.unsigned_abs() > 1 {
                self.scroll = self.scroll.saturating_add_signed(s);
            }
            return PlanEffect::None;
        }
        match key {
            KeyCode::Char('g') | KeyCode::Home => self.cursor = 0,
            KeyCode::Char('G') | KeyCode::End => self.cursor = self.rows.len().saturating_sub(1),
            KeyCode::Char('s') => {
                self.source = !self.source;
                self.cursor = 0;
                self.scroll = 0;
                self.sel = None;
            }
            KeyCode::Char('v') => {
                self.sel = if self.sel.is_some() {
                    None
                } else {
                    Some(self.cursor)
                };
            }
            KeyCode::Char('c') => return self.comment_lines(d),
            KeyCode::Char('r' | 'x') => return self.on_thread(d, key),
            k => return PlanEffect::Unhandled { node: None, key: k },
        }
        PlanEffect::None
    }

    fn comment_lines(&mut self, d: &PlanData) -> PlanEffect {
        let Some(doc) = &d.doc else {
            return PlanEffect::None;
        };
        let (lo, hi) = self.sel_range();
        let src: Vec<usize> = self
            .rows
            .iter()
            .skip(lo)
            .take(hi + 1 - lo)
            .filter_map(|r| match r {
                PlanRow::Md { src, .. } => Some(*src),
                PlanRow::Comment { .. } => None,
            })
            .collect();
        let q = match (src.iter().min(), src.iter().max()) {
            (Some(&a), Some(&b)) => super::comments::quote_for(d, doc, a, b),
            _ => None,
        };
        let Some(q) = q else {
            return PlanEffect::Flash {
                text: "这一行不是计划里可以评论的文字（标题、brief、完成条件、计划正文才行）"
                    .into(),
                error: true,
            };
        };
        self.sel = None;
        // A cut quote says so, and loses the space it was cut after (#307).
        let line = q.quote.split('\n').next().unwrap_or("").trim();
        let first: String = if line.chars().count() > 24 || q.quote.contains('\n') {
            let cut: String = line.chars().take(24).collect();
            format!("{}…", cut.trim_end())
        } else {
            line.to_owned()
        };
        PlanEffect::Prompt {
            label: format!("评论「{first}」"),
            purpose: PromptFor::Comment(q),
        }
    }

    /// `r` / `x` act on the thread under the cursor, or the first one under the cursor's line.
    fn on_thread(&self, d: &PlanData, key: KeyCode) -> PlanEffect {
        let at = self.rows.get(self.cursor);
        let id = match at {
            Some(PlanRow::Comment { thread, tone, .. })
                if *tone != Tone::Orphan || !thread.is_empty() =>
            {
                Some(thread.clone())
            }
            Some(PlanRow::Md {
                commented: true, ..
            }) => self
                .rows
                .iter()
                .skip(self.cursor + 1)
                .find_map(|r| match r {
                    PlanRow::Comment { thread, tone, .. } if *tone != Tone::Orphan => {
                        Some(thread.clone())
                    }
                    _ => None,
                }),
            _ => None,
        };
        let thread = id.and_then(|id| d.threads.iter().find(|t| t.id == id));
        let Some(t) = thread else {
            return PlanEffect::Flash {
                text: "把光标移到一条评论上再按 r 回复 / x 解决".into(),
                error: true,
            };
        };
        if key == KeyCode::Char('r') {
            return PlanEffect::Prompt {
                label: "回复这条评论".into(),
                purpose: PromptFor::Reply(t.id.clone()),
            };
        }
        let (method, ok) = if t.resolved() {
            ("comment.reopen", "已重新打开")
        } else {
            ("comment.resolve", "已解决")
        };
        PlanEffect::Call {
            label: ok.trim_start_matches('已').into(),
            ok: ok.into(),
            method,
            params: json!({"threadId": t.id}),
        }
    }

    fn tree_key(&mut self, d: &PlanData, key: KeyCode) -> PlanEffect {
        let ids: Vec<&str> = d.ordered().into_iter().map(|n| n.id.as_str()).collect();
        let cur = self
            .selected(d)
            .and_then(|s| ids.iter().position(|id| *id == s.id))
            .unwrap_or(0);
        let mv = match key {
            KeyCode::Char('j') | KeyCode::Down => Some(cur + 1),
            KeyCode::Char('k') | KeyCode::Up => Some(cur.saturating_sub(1)),
            _ => None,
        };
        if let Some(i) = mv {
            if let Some(id) = ids.get(i.min(ids.len().saturating_sub(1))) {
                self.tree_sel = Some((*id).to_owned());
            }
            // Leaving the node disarms p.
            let _ = self
                .card
                .key(d, &super::plandata::PlanNode::default(), None, 'j');
            return PlanEffect::None;
        }
        let Some(sel) = self.selected(d).cloned() else {
            return PlanEffect::None;
        };
        match key {
            KeyCode::Char('c') => PlanEffect::Prompt {
                label: format!("评论「{}」这个节点", sel.title),
                purpose: PromptFor::NodeComment(sel.id),
            },
            KeyCode::Char('p') => self.card.key(d, &sel, None, 'p').into(),
            k => {
                let _ = self.card.key(d, &sel, None, 'j');
                PlanEffect::Unhandled {
                    node: Some(sel.id),
                    key: k,
                }
            }
        }
    }

    /// The text typed in the input the view asked for.
    #[must_use]
    pub fn submit(purpose: &PromptFor, text: &str) -> PlanEffect {
        let text = text.trim();
        if let PromptFor::SendBack(ask) = purpose {
            return super::review::send_back(ask, text).into();
        }
        if text.is_empty() {
            return PlanEffect::None;
        }
        match purpose {
            PromptFor::Comment(q) => PlanEffect::Call {
                label: "评论".into(),
                ok: "已评论".into(),
                method: "comment.add",
                params: json!({
                    "taskId": q.task_id, "field": q.field.as_str(), "quote": q.quote,
                    "prefix": q.prefix, "suffix": q.suffix, "body": text,
                }),
            },
            PromptFor::NodeComment(task) => PlanEffect::Call {
                label: "评论".into(),
                ok: "已评论这个节点".into(),
                method: "comment.add",
                params: json!({"taskId": task, "field": "node", "body": text}),
            },
            PromptFor::Reply(thread) => PlanEffect::Call {
                label: "回复".into(),
                ok: "已回复".into(),
                method: "comment.reply",
                params: json!({"threadId": thread, "body": text}),
            },
            PromptFor::SendBack(_) => PlanEffect::None,
        }
    }
}

/// A refusal in the TUI's words: approve lists what each node lacks (§9 #10), a plan check says
/// why it did not start, anything else gives the daemon's message with its hint.
#[must_use]
pub fn refusal(label: &str, method: &str, e: &CaptainError) -> Vec<String> {
    match (method, e.body.code) {
        ("plan.approve", _) => vec![super::review::refusal(e)],
        ("plan.check", ErrorCode::Conflict) => {
            vec!["这棵树已经在检查了，等它的意见出来再按 K".into()]
        }
        ("plan.check", ErrorCode::Validation) => vec!["这里没有可检查的拆分：先加子任务".into()],
        _ => crate::panel::sidebar::error_lines(label, e),
    }
}

/// Calls and prompts a plan view sent through the frame, by tag, so their answers come back to it.
#[derive(Debug, Default)]
pub struct Tags {
    prefix: &'static str,
    prompts: HashMap<String, PromptFor>,
    /// Call tag → (label, notice on success, method).
    calls: HashMap<String, (String, String, &'static str)>,
    seq: u64,
}

impl Tags {
    #[must_use]
    pub fn new(prefix: &'static str) -> Self {
        Self {
            prefix,
            ..Self::default()
        }
    }

    fn tag(&mut self, kind: &str) -> String {
        self.seq += 1;
        format!("{}{kind}:{}", self.prefix, self.seq)
    }

    /// The frame's effect for a plan effect.
    pub fn effect(&mut self, e: PlanEffect) -> Effect {
        match e {
            PlanEffect::None | PlanEffect::Unhandled { .. } => Effect::None,
            PlanEffect::Flash { text, error } => {
                if error {
                    Effect::error(vec![text])
                } else {
                    Effect::info(text)
                }
            }
            PlanEffect::Call {
                label,
                ok,
                method,
                params,
            } => {
                let tag = self.tag("call");
                self.calls.insert(tag.clone(), (label.clone(), ok, method));
                Effect::Call {
                    label,
                    method,
                    params,
                    confirmed: false,
                    then: Some(tag),
                }
            }
            PlanEffect::Prompt { label, purpose } => {
                let tag = self.tag("prompt");
                self.prompts.insert(tag.clone(), purpose);
                Effect::Prompt {
                    label,
                    tag,
                    initial: String::new(),
                }
            }
            PlanEffect::Back => Effect::Tab(0),
        }
    }

    /// The outcome of one of our calls, in words; `None` when the tag is not ours.
    pub fn reply(&mut self, tag: &str, result: &Result<Value, CaptainError>) -> Option<Effect> {
        let (label, ok, method) = self.calls.remove(tag)?;
        Some(match result {
            Ok(_) => Effect::info(ok),
            Err(e) => Effect::error(refusal(&label, method, e)),
        })
    }

    /// The text typed into one of our prompts; `None` when the tag is not ours.
    pub fn prompted(&mut self, tag: &str, text: &str) -> Option<Effect> {
        let purpose = self.prompts.remove(tag)?;
        let e = PlanView::submit(&purpose, text);
        Some(self.effect(e))
    }
}

/// Tab 2 of the task page: [`PlanView`] on the tree's own plan data, which it reads through the
/// frame whenever the daemon's state moves.
#[derive(Debug)]
pub struct PlanTab {
    view: PlanView,
    feed: super::planfetch::Feed,
    tags: Tags,
    /// T1's tree edits (o/E/s/+/d/M/b), run on the plan tree's selection.
    edits: super::tree::TreeView,
    /// The prose and plan version handed to `$EDITOR` with `w`.
    prose_base: Option<(String, u64)>,
}

impl Default for PlanTab {
    fn default() -> Self {
        Self {
            view: PlanView::default(),
            feed: super::planfetch::Feed::new("tab:"),
            tags: Tags::new("plan:"),
            edits: super::tree::TreeView::default(),
            prose_base: None,
        }
    }
}

impl PlanTab {
    /// `w`: PLAN.md's prose in `$EDITOR` (TUI.md §3; `plan.setProse` had no way in from the TUI).
    fn edit_prose(&mut self) -> Effect {
        let doc = self.feed.data.doc.as_ref();
        let text = doc.map_or("", super::plandata::PlanDoc::prose).to_owned();
        let version = doc.and_then(|d| d.plan.as_ref()).map_or(0, |p| p.version);
        self.prose_base = Some((text.clone(), version));
        Effect::Edit {
            tag: "prose".into(),
            text,
        }
    }

    fn prose_saved(&mut self, result: Result<Value, CaptainError>, root: &str) -> Effect {
        let Some((before, version)) = self.prose_base.take() else {
            return Effect::None;
        };
        match result {
            Ok(Value::String(after)) if after.trim_end() != before.trim_end() => Effect::call(
                "保存计划正文",
                "plan.setProse",
                json!({"id": root, "prose": after, "expectVersion": version}),
            ),
            Ok(_) => Effect::info("计划正文没改"),
            Err(e) => Effect::error(vec![e.body.message]),
        }
    }

    fn effect(&mut self, e: PlanEffect, sel_before: &str) -> Effect {
        let out = self.tags.effect(e);
        // A node picked in the plan tree is the page's selection: tab 1 shows it too.
        match self.view.tree_sel() {
            Some(now) if now != sel_before => {
                Effect::Many(vec![Effect::Select(now.to_owned()), out])
            }
            _ => out,
        }
    }
}

impl View for PlanTab {
    fn title(&self) -> &'static str {
        "plan"
    }

    fn disarm(&mut self) {
        self.view.disarm();
        self.edits.disarm();
    }

    /// Esc here goes back to the tree tab (or clears a selection) first.
    fn idle(&self) -> bool {
        false
    }

    fn draw(&mut self, f: &mut Frame<'_>, area: Rect, _cx: &Cx<'_>) {
        self.view.draw(f, area, &self.feed.data);
    }

    fn key(&mut self, key: &KeyEvent, cx: &Cx<'_>) -> Effect {
        if key.code == KeyCode::Char('w') {
            return self.edit_prose();
        }
        self.view.follow(cx.sel);
        let e = self.view.key(&self.feed.data, key.code);
        if let PlanEffect::Unhandled {
            node: Some(node), ..
        } = &e
        {
            let on = Cx { sel: node, ..*cx };
            if let Some(edit) = self.edits.edit_key(key, &on) {
                let sel = self.effect(PlanEffect::None, cx.sel);
                return Effect::Many(vec![sel, edit]);
            }
        }
        self.effect(e, cx.sel)
    }

    fn hints(&self, _cx: &Cx<'_>) -> Vec<String> {
        vec![self.view.hint().trim().to_owned()]
    }

    fn buttons(&self, cx: &Cx<'_>) -> Vec<Button> {
        let mut out = Vec::new();
        if cx.root_node().is_some_and(|n| n.phase == "draft") {
            out.push(Button::ch("✅", "批准", "y y", 'y').urgent());
        }
        out.extend([
            Button::ch("💬", "评论", "c", 'c'),
            Button::ch("🔎", "检查拆分", "K", 'K'),
            Button::ch("✏️", "写正文", "w", 'w'),
            Button::new("🔀", "树/文档", "tab", KeyCode::Tab),
            Button::ch("🌳", "任务页", "1", '1'),
        ]);
        out
    }

    fn mouse(&mut self, m: Mouse, x: u16, y: u16, cx: &Cx<'_>) -> Effect {
        self.view.follow(cx.sel);
        self.disarm();
        match m {
            Mouse::Click | Mouse::Double => {
                self.view.click(x, y);
            }
            Mouse::WheelDown => self.view.wheel(true),
            Mouse::WheelUp => self.view.wheel(false),
            Mouse::Right => {}
        }
        self.effect(PlanEffect::None, cx.sel)
    }

    fn changed(&mut self, cx: &Cx<'_>) -> Effect {
        self.view.follow(cx.sel);
        self.feed.changed(cx)
    }

    fn reply(&mut self, tag: &str, result: Result<Value, CaptainError>, cx: &Cx<'_>) -> Effect {
        if tag == "prose" {
            return self.prose_saved(result, cx.root);
        }
        if let Some(e) = self.tags.reply(tag, &result) {
            return e;
        }
        if self.feed.reply(tag, result.clone()) {
            return Effect::None;
        }
        self.edits.answer(tag, result, cx)
    }

    fn prompted(&mut self, tag: &str, text: String, cx: &Cx<'_>) -> Effect {
        match self.tags.prompted(tag, &text) {
            Some(e) => e,
            None => self.edits.answer_prompt(tag, &text, cx),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::plandata::fixtures::node;
    use super::super::plandata::{Anchor, Comment, Field, Plan, PlanDoc, Section, Thread};
    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    fn data() -> PlanData {
        let mut a = node("t_a", Some("t_r"), "后端接口");
        a.brief = "重试三次再报错".into();
        a.model = Some("sonnet".into());
        a.size = Some("M".into());
        PlanData {
            root_id: "t_r".into(),
            nodes: vec![node("t_r", None, "登录改版"), a, node("t_b", Some("t_r"), "登录页面")],
            doc: Some(PlanDoc {
                plan: Some(Plan { prose: "- **先**做接口".into(), version: 1 }),
                markdown: "# 登录改版\n\n- **先**做接口\n\n## 后端接口\n\n重试三次再报错\n\nsize M · model sonnet\n".into(),
                sections: vec![
                    Section { task_id: "t_r".into(), field: Field::Title, line: 0 },
                    Section { task_id: "t_r".into(), field: Field::PlanProse, line: 2 },
                    Section { task_id: "t_a".into(), field: Field::Title, line: 4 },
                    Section { task_id: "t_a".into(), field: Field::Brief, line: 6 },
                ],
            }),
            loaded: true,
            ..PlanData::default()
        }
    }

    fn screen(v: &mut PlanView, d: &PlanData) -> String {
        let mut t = Terminal::new(TestBackend::new(120, 20)).unwrap();
        t.draw(|f| v.draw(f, f.area(), d)).unwrap();
        let buf = t.backend().buffer().clone();
        let mut s = String::new();
        for y in 0..buf.area.height {
            let mut skip = 0;
            for x in 0..buf.area.width {
                if skip > 0 {
                    skip -= 1;
                    continue;
                }
                let sym = buf[(x, y)].symbol();
                skip = text_width(sym).saturating_sub(1);
                s.push_str(sym);
            }
            s.push('\n');
        }
        s
    }

    #[test]
    fn draws_rendered_and_source_with_plan_facts() {
        let d = data();
        let mut v = PlanView::default();
        let s = screen(&mut v, &d);
        assert!(s.contains("• 先做接口"), "{s}");
        assert!(!s.contains("## 后端接口"));
        assert!(s.contains("📝 后端接口"));
        assert!(s.contains("sonnet · 大小 M"));
        v.key(&d, KeyCode::Char('s'));
        let s = screen(&mut v, &d);
        assert!(s.contains("## 后端接口"));
        assert!(s.contains("**先**做接口"));
    }

    #[test]
    fn c_on_a_brief_line_quotes_it_and_submit_adds_the_comment() {
        let d = data();
        let mut v = PlanView::default();
        screen(&mut v, &d);
        let row = v
            .rows
            .iter()
            .position(|r| r.text() == "重试三次再报错")
            .unwrap();
        for _ in 0..row {
            v.key(&d, KeyCode::Char('j'));
        }
        let PlanEffect::Prompt { label, purpose } = v.key(&d, KeyCode::Char('c')) else {
            panic!("c prompts");
        };
        assert_eq!(label, "评论「重试三次再报错」");
        let PlanEffect::Call { method, params, .. } = PlanView::submit(&purpose, "五次吧")
        else {
            panic!("submit calls");
        };
        assert_eq!(method, "comment.add");
        assert_eq!(params["field"], "brief");
        assert_eq!(params["quote"], "重试三次再报错");
        // A heading row that is no field: refused in words.
        v.key(&d, KeyCode::Char('g'));
        v.key(&d, KeyCode::Char('j'));
        assert!(matches!(
            v.key(&d, KeyCode::Char('c')),
            PlanEffect::Flash { error: true, .. }
        ));
    }

    #[test]
    fn r_and_x_act_on_the_thread_under_the_line() {
        let mut d = data();
        d.threads.push(Thread {
            id: "ct_1".into(),
            task_id: "t_a".into(),
            field: Field::Brief,
            quote: "重试三次再报错".into(),
            anchor: Some(Anchor { start: 0, end: 7 }),
            label: None,
            state: "open".into(),
            comments: vec![Comment {
                id: "c_1".into(),
                author: "user".into(),
                body: "五次吧".into(),
            }],
        });
        let mut v = PlanView::default();
        let s = screen(&mut v, &d);
        assert!(s.contains("💬 你：五次吧"));
        assert!(s.contains("💬1 后端接口"));
        let row = v
            .rows
            .iter()
            .position(|r| r.text() == "重试三次再报错")
            .unwrap();
        for _ in 0..row {
            v.key(&d, KeyCode::Char('j'));
        }
        assert!(matches!(
            v.key(&d, KeyCode::Char('r')),
            PlanEffect::Prompt {
                purpose: PromptFor::Reply(_),
                ..
            }
        ));
        let PlanEffect::Call { method, .. } = v.key(&d, KeyCode::Char('x')) else {
            panic!("x resolves");
        };
        assert_eq!(method, "comment.resolve");
        d.threads[0].state = "resolved".into();
        screen(&mut v, &d);
        v.key(&d, KeyCode::Char('j'));
        let PlanEffect::Call { method, .. } = v.key(&d, KeyCode::Char('x')) else {
            panic!("x reopens");
        };
        assert_eq!(method, "comment.reopen");
    }

    #[test]
    fn y_twice_approves_and_warns_about_open_comments() {
        let mut d = data();
        let mut v = PlanView::default();
        let PlanEffect::Flash { text, error } = v.key(&d, KeyCode::Char('y')) else {
            panic!("first y arms");
        };
        assert!(!error);
        assert_eq!(text, "再按一次 y 批准「登录改版」的计划，开始按计划跑");
        assert!(matches!(
            v.key(&d, KeyCode::Char('y')),
            PlanEffect::Call {
                method: "plan.approve",
                ..
            }
        ));
        d.threads.push(Thread {
            id: "ct_1".into(),
            task_id: "t_a".into(),
            field: Field::Node,
            quote: String::new(),
            anchor: None,
            label: None,
            state: "open".into(),
            comments: vec![],
        });
        let PlanEffect::Flash { text, .. } = v.key(&d, KeyCode::Char('y')) else {
            panic!("arms again");
        };
        assert!(text.starts_with("还有 1 条评论没解决。再按一次 y 照样批准"));
        // Something else in between disarms.
        v.key(&d, KeyCode::Char('j'));
        assert!(matches!(
            v.key(&d, KeyCode::Char('y')),
            PlanEffect::Flash { .. }
        ));
    }

    #[test]
    fn a_second_y_counts_only_soon_and_on_the_plan_it_armed_on() {
        let mut d = data();
        let mut v = PlanView::default();
        let y = KeyCode::Char('y');
        let arms = |e: PlanEffect| matches!(e, PlanEffect::Flash { .. });
        // Disarmed by input the view never saw (#247).
        assert!(arms(v.key(&d, y)));
        v.disarm();
        assert!(arms(v.key(&d, y)));
        // Too late: the y only arms again.
        if let Some(a) = &mut v.approve_armed {
            a.at = Instant::now()
                .checked_sub(ARMED_FOR + Duration::from_secs(1))
                .unwrap_or_else(Instant::now);
        }
        assert!(arms(v.key(&d, y)));
        // The tree changed in between: asks again, saying so.
        d.nodes[1].version += 1;
        let PlanEffect::Flash { text, error } = v.key(&d, y) else {
            panic!("re-arms on a changed plan");
        };
        assert!(text.starts_with("计划刚改过。"), "{text}");
        assert!(error);
        assert!(matches!(
            v.key(&d, y),
            PlanEffect::Call {
                method: "plan.approve",
                ..
            }
        ));
    }

    #[test]
    fn a_leaf_without_acceptance_is_named_at_the_first_y() {
        let mut d = data();
        let leaf = d
            .nodes
            .iter_mut()
            .find(|n| n.parent_id.is_some() && n.child_count == 0)
            .expect("a leaf");
        leaf.acceptance.clear();
        let title = leaf.title.clone();
        let mut v = PlanView::default();
        for _ in 0..2 {
            let PlanEffect::Flash { text, error } = v.key(&d, KeyCode::Char('y')) else {
                panic!("names what is missing");
            };
            assert!(error);
            assert!(text.contains(&format!("「{title}」缺完成条件")), "{text}");
            assert!(text.contains("改验收标准"), "{text}");
        }
    }

    #[test]
    fn tree_keys_comment_nodes_and_pass_edits_to_the_frame() {
        let d = data();
        let mut v = PlanView::default();
        screen(&mut v, &d);
        v.key(&d, KeyCode::Tab);
        v.key(&d, KeyCode::Char('j'));
        let PlanEffect::Prompt { label, purpose } = v.key(&d, KeyCode::Char('c')) else {
            panic!("c on a node");
        };
        assert_eq!(label, "评论「后端接口」这个节点");
        assert_eq!(purpose, PromptFor::NodeComment("t_a".into()));
        assert_eq!(
            v.key(&d, KeyCode::Char('s')),
            PlanEffect::Unhandled {
                node: Some("t_a".into()),
                key: KeyCode::Char('s')
            }
        );
        let PlanEffect::Call { params, .. } = v.key(&d, KeyCode::Char('K')) else {
            panic!("K checks");
        };
        // A leaf: its parent's split is checked.
        assert_eq!(params["id"], "t_r");
        assert_eq!(v.key(&d, KeyCode::Esc), PlanEffect::Back);
    }
}
