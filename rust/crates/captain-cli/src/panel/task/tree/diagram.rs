//! The tree tab's diagram view (`v`): nodes as boxes with their status emoji, lines from parent to
//! children, dependency arrows between boxes of one column, progress bars on parents. The list
//! stays the default; this draws the same rows, so folding and selection carry over.
//!
//! A tree wider or taller than the page scrolls to keep the selected box in sight; a page too
//! narrow for one box falls back to the list.

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style};

use super::super::Cx;
use super::helpers::{is_plan_checking, is_verifying, usd, verdict_text};
use crate::panel::model::{Node, icon_of};

mod layout;
mod paint;
#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests;

pub use layout::MIN_BOX_W;
use layout::{Layout, Row};
use paint::{Face, paint};

/// Scroll offset into the diagram, and each visible box's cells from the last draw.
#[derive(Debug, Default)]
pub struct Diagram {
    off: (u16, u16),
    hits: Vec<(Rect, String)>,
    layout: Layout,
}

impl Diagram {
    /// Draws `rows` (depth-first, folded subtrees left out) into `area`.
    pub fn draw(
        &mut self,
        f: &mut Frame<'_>,
        area: Rect,
        cx: &Cx<'_>,
        rows: &[(usize, &Node)],
        folded: &dyn Fn(&str) -> bool,
    ) {
        let list: Vec<Row> = rows
            .iter()
            .map(|(depth, n)| Row {
                id: n.id.clone(),
                depth: *depth,
            })
            .collect();
        let deps: Vec<(String, String)> = cx
            .data
            .deps
            .iter()
            .map(|d| (d.blocker_id.clone(), d.blocked_id.clone()))
            .collect();
        self.layout = Layout::new(&list, &deps, area.width);
        let drawn: Vec<(&str, &str)> = self
            .layout
            .deps
            .iter()
            .filter_map(|d| {
                let a = self.layout.boxes.get(d.from)?;
                let b = self.layout.boxes.get(d.to)?;
                Some((a.id.as_str(), b.id.as_str()))
            })
            .collect();
        let face = |i: usize| {
            let Some((_, n)) = rows.get(i) else {
                return face_of(cx, None, false, 0);
            };
            // Waits the lanes don't show (on a box in another column) count on the box itself.
            let hidden = cx
                .data
                .deps
                .iter()
                .filter(|d| d.blocked_id == n.id)
                .filter(|d| !drawn.contains(&(d.blocker_id.as_str(), d.blocked_id.as_str())))
                .count();
            face_of(cx, Some(n), folded(&n.id), hidden)
        };
        let buf = paint(
            &self.layout,
            Style::default().fg(Color::DarkGray),
            Style::default().fg(Color::Magenta),
            &face,
        );
        self.follow(cx.sel, area);
        let (ox, oy) = self.off;
        let out = f.buffer_mut();
        for y in 0..area.height {
            for x in 0..area.width {
                let src = Position::new(ox + x, oy + y);
                let dst = (area.x + x, area.y + y);
                let Some(cell) = buf.cell(src) else {
                    out[dst].reset();
                    continue;
                };
                let mut cell = cell.clone();
                // A wide glyph cut by the right edge would spill out of the area.
                if x + 1 == area.width && unicode_width::UnicodeWidthStr::width(cell.symbol()) > 1 {
                    cell.set_symbol(" ");
                }
                out[dst] = cell;
            }
        }
        self.hits.clear();
        let w = self.layout.box_w;
        for b in &self.layout.boxes {
            let r = Rect::new(b.x, b.y, w, layout::BOX_H);
            let view = Rect::new(ox, oy, area.width, area.height);
            let seen = r.intersection(view);
            if !seen.is_empty() {
                self.hits.push((
                    Rect::new(
                        area.x + seen.x - ox,
                        area.y + seen.y - oy,
                        seen.width,
                        seen.height,
                    ),
                    b.id.clone(),
                ));
            }
        }
    }

    /// Scrolls the least that puts the selected box in `area`; its top-left wins when it can't fit.
    fn follow(&mut self, sel: &str, area: Rect) {
        let max_x = self.layout.width.saturating_sub(area.width);
        let max_y = self.layout.height.saturating_sub(area.height);
        let (mut ox, mut oy) = self.off;
        if let Some(b) = self.layout.find(sel) {
            let (w, h) = (self.layout.box_w, layout::BOX_H);
            if b.x + w > ox + area.width {
                ox = (b.x + w).saturating_sub(area.width);
            }
            if b.x < ox {
                ox = b.x;
            }
            if b.y + h > oy + area.height {
                oy = (b.y + h).saturating_sub(area.height);
            }
            if b.y < oy {
                oy = b.y;
            }
        }
        self.off = (ox.min(max_x), oy.min(max_y));
    }

    /// `◂▴▾▸` for each side with boxes beyond `area`, the area the diagram was drawn in.
    #[must_use]
    pub fn more(&self, area: Rect) -> String {
        let (ox, oy) = self.off;
        let l = &self.layout;
        [
            (ox > 0, '◂'),
            (oy > 0, '▴'),
            (l.height > oy + area.height, '▾'),
            (l.width > ox + area.width, '▸'),
        ]
        .iter()
        .filter(|(on, _)| *on)
        .map(|(_, c)| *c)
        .collect()
    }

    /// The box under a click.
    #[must_use]
    pub fn hit(&self, x: u16, y: u16) -> Option<String> {
        let at = Position::new(x, y);
        self.hits
            .iter()
            .find(|(r, _)| r.contains(at))
            .map(|(_, id)| id.clone())
    }

    /// The row under the selected box, for the action menu to open at.
    #[must_use]
    pub fn below(&self, id: &str) -> Option<u16> {
        self.hits
            .iter()
            .find(|(_, x)| x == id)
            .map(|(r, _)| r.y + r.height)
    }

    /// The nearest box above (`up`) or below in the same column, as the eye moves.
    #[must_use]
    pub fn vertical(&self, id: &str, up: bool) -> Option<String> {
        let b = self.layout.find(id)?;
        self.layout
            .boxes
            .iter()
            .filter(|o| o.depth == b.depth && if up { o.y < b.y } else { o.y > b.y })
            .min_by_key(|o| o.y.abs_diff(b.y))
            .map(|o| o.id.clone())
    }
}

/// The box's look: status emoji and title; progress on a parent, verdict, model and cost on any.
fn face_of(cx: &Cx<'_>, n: Option<&Node>, folded: bool, waits: usize) -> Face {
    let Some(n) = n else {
        return Face {
            title: String::new(),
            meta: Vec::new(),
            border: Style::default(),
            heavy: false,
        };
    };
    let d = cx.data;
    let icon = if is_verifying(d, n) || is_plan_checking(d, n) {
        "🔍"
    } else {
        icon_of(d, n)
    };
    let dim = Style::default().fg(Color::DarkGray);
    let mut meta: Vec<(String, Style)> = Vec::new();
    if folded {
        meta.push((
            format!("+{} ", n.child_count),
            Style::default().fg(Color::Cyan),
        ));
    }
    if waits > 0 {
        meta.push((format!("⇠{waits} "), Style::default().fg(Color::Magenta)));
    }
    let b = &n.badges;
    // Eight cells of bar: what is done in green, the rest dim.
    if let Some(full) = (b.done.min(b.total) * 8).checked_div(b.total) {
        let full = usize::try_from(full).unwrap_or(0);
        meta.push(("━".repeat(full), Style::default().fg(Color::Green)));
        meta.push(("─".repeat(8 - full), dim));
        meta.push((format!(" {}/{} ", b.done, b.total), Style::default()));
    }
    let mut parts: Vec<String> = Vec::new();
    if let Some(v) = verdict_text(n) {
        parts.push(v);
    }
    match d.run_of(n) {
        Some(r) => parts.push(r.model.clone()),
        None => parts.extend(n.model.clone()),
    }
    if b.cost_usd > 0.0 {
        parts.push(usd(b.cost_usd, b.cost_is_estimate));
    }
    if parts.is_empty() && b.total == 0 {
        parts.push(state_word(&n.display_state).into());
    }
    if !parts.is_empty() {
        meta.push((parts.join(" · "), dim));
    }
    let sel = n.id == cx.sel;
    let border = if sel {
        Style::default()
            .fg(Color::Yellow)
            .add_modifier(Modifier::BOLD)
    } else {
        match icon {
            "🙋" => Style::default().fg(Color::Red),
            "❌" => Style::default().fg(Color::Yellow),
            "🔄" | "🔍" | "💤" => Style::default().fg(Color::Cyan),
            "✅" => Style::default().fg(Color::Green),
            "📝" | "🔀" | "⛔" | "📦" => dim,
            _ => Style::default(),
        }
    };
    Face {
        title: format!("{icon} {}", n.title),
        meta,
        border,
        heavy: sel,
    }
}

/// A leaf with nothing else to show says what its emoji means.
fn state_word(s: &str) -> &'static str {
    match s {
        "draft" => "草稿",
        "running" => "进行中",
        "failed" => "失败",
        "blocked" => "等待中",
        "verify" => "验收中",
        "done" => "完成",
        "cancelled" => "已取消",
        "archived" => "已归档",
        _ => "待办",
    }
}
