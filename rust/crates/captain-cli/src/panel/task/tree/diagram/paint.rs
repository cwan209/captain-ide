//! Paints a [`Layout`] onto an off-screen buffer: lines first, as direction masks merged per cell
//! (so a trunk meeting a stub reads `├`, crossing lanes read `┼`), then the boxes over them.

use std::collections::HashMap;

use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::Style;
use unicode_width::UnicodeWidthStr;

use super::layout::{BOX_H, Layout};
use crate::panel::sidebar::fit;

const UP: u8 = 1;
const DOWN: u8 = 2;
const LEFT: u8 = 4;
const RIGHT: u8 = 8;

/// What a box shows: two text rows and how its border looks.
#[derive(Debug, Clone)]
pub struct Face {
    pub title: String,
    pub meta: Vec<(String, Style)>,
    pub border: Style,
    pub heavy: bool,
}

#[derive(Debug, Default)]
struct Lines {
    cells: HashMap<(u16, u16), (u8, Style)>,
}

impl Lines {
    fn add(&mut self, x: u16, y: u16, mask: u8, style: Style) {
        let e = self.cells.entry((x, y)).or_insert((0, style));
        e.0 |= mask;
        e.1 = style;
    }

    /// From `x0` to `x1` on row `y`; an open end runs on into a box border.
    fn h(&mut self, x0: u16, x1: u16, y: u16, open: (bool, bool), style: Style) {
        let (a, b) = (x0.min(x1), x0.max(x1));
        for x in a..=b {
            let mut m = 0;
            if x > a || open.0 {
                m |= LEFT;
            }
            if x < b || open.1 {
                m |= RIGHT;
            }
            self.add(x, y, m, style);
        }
    }

    fn v(&mut self, x: u16, y0: u16, y1: u16, style: Style) {
        let (a, b) = (y0.min(y1), y0.max(y1));
        for y in a..=b {
            let mut m = 0;
            if y > a {
                m |= UP;
            }
            if y < b {
                m |= DOWN;
            }
            self.add(x, y, m, style);
        }
    }
}

const fn glyph(m: u8) -> &'static str {
    match m {
        1..=3 => "│",
        4 | 8 | 12 => "─",
        9 => "╰",
        5 => "╯",
        10 => "╭",
        6 => "╮",
        11 => "├",
        7 => "┤",
        14 => "┬",
        13 => "┴",
        15 => "┼",
        _ => " ",
    }
}

/// The whole diagram, `face` giving each box's look by its index in `layout.boxes`.
#[must_use]
pub fn paint(layout: &Layout, tree: Style, dep: Style, face: &dyn Fn(usize) -> Face) -> Buffer {
    let mut buf = Buffer::empty(Rect::new(0, 0, layout.width.max(1), layout.height.max(1)));
    let w = layout.box_w;
    let mut lines = Lines::default();
    for b in &layout.boxes {
        let (Some(first), Some(last)) = (b.kids.first(), b.kids.last()) else {
            continue;
        };
        let (Some(first), Some(last)) = (layout.boxes.get(*first), layout.boxes.get(*last)) else {
            continue;
        };
        let tx = super::layout::trunk_x(first);
        lines.h(b.x + w, tx, b.y + 1, (true, false), tree);
        lines.v(tx, b.y + 1, last.y + 1, tree);
        for k in &b.kids {
            if let Some(k) = layout.boxes.get(*k) {
                lines.h(tx, k.x - 1, k.y + 1, (false, true), tree);
            }
        }
    }
    let mut arrows = Vec::new();
    for d in &layout.deps {
        let (Some(a), Some(b)) = (layout.boxes.get(d.from), layout.boxes.get(d.to)) else {
            continue;
        };
        let x0 = a.x + w;
        lines.h(x0, d.x, a.y + 2, (true, false), dep);
        lines.v(d.x, a.y + 2, b.y + 2, dep);
        lines.h(x0, d.x, b.y + 2, (true, false), dep);
        arrows.push((x0, b.y + 2));
    }
    for ((x, y), (m, style)) in &lines.cells {
        set(&mut buf, *x, *y, glyph(*m), *style);
    }
    // The blocked end gets the arrowhead: "this one waits for that one".
    for (x, y) in arrows {
        set(&mut buf, x, y, "◂", dep);
    }
    for (i, b) in layout.boxes.iter().enumerate() {
        draw_box(&mut buf, b.x, b.y, w, &face(i));
    }
    buf
}

fn set(buf: &mut Buffer, x: u16, y: u16, s: &str, style: Style) {
    if buf.area.contains(ratatui::layout::Position::new(x, y)) {
        buf.set_string(x, y, s, style);
    }
}

fn draw_box(buf: &mut Buffer, x: u16, y: u16, w: u16, face: &Face) {
    let (tl, tr, bl, br, hz, vt) = if face.heavy {
        ("┏", "┓", "┗", "┛", "━", "┃")
    } else {
        ("╭", "╮", "╰", "╯", "─", "│")
    };
    let inner = usize::from(w.saturating_sub(2));
    let bar = hz.repeat(inner);
    set(buf, x, y, &format!("{tl}{bar}{tr}"), face.border);
    set(
        buf,
        x,
        y + BOX_H - 1,
        &format!("{bl}{bar}{br}"),
        face.border,
    );
    for row in 1..BOX_H - 1 {
        set(buf, x, y + row, vt, face.border);
        set(buf, x + w - 1, y + row, vt, face.border);
        set(buf, x + 1, y + row, &" ".repeat(inner), Style::default());
    }
    let title = fit(&face.title, inner);
    set(buf, x + 1, y + 1, &title, Style::default());
    let mut at = x + 1;
    let mut room = inner;
    for (text, style) in &face.meta {
        if room == 0 {
            break;
        }
        let t = fit(text, room);
        let tw = t.width();
        set(buf, at, y + 2, &t, *style);
        at += u16::try_from(tw).unwrap_or(0);
        room = room.saturating_sub(tw);
    }
}
