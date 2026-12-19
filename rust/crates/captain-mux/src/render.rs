//! Composes every pane's emulator into one screen-sized cell grid and writes only what changed.
//! The diff works per row-range, not per cell, because a narrow char written over half of a wide
//! one makes real terminals erase the other half too, and our previous frame would no longer match.

use std::fmt::Write as _;

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::{Color, CursorShape};

use crate::layout::{Rect, Split};
use alacritty_terminal::Term;
use alacritty_terminal::term::cell::Cell;

use crate::screen::{Collector, Screen};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Col {
    #[default]
    Default,
    Idx(u8),
    Rgb(u8, u8, u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Style {
    pub fg: Col,
    pub bg: Col,
    pub attrs: u16,
}

const BOLD: u16 = 1;
const DIM: u16 = 2;
const ITALIC: u16 = 4;
const UNDERLINE: u16 = 8;
const INVERSE: u16 = 16;
const STRIKE: u16 = 32;
const HIDDEN: u16 = 64;
const UNDERCURL: u16 = 128;

#[derive(Clone, Debug, PartialEq, Eq, Default)]
pub struct FCell {
    pub ch: char,
    /// Combining marks and emoji modifiers that ride on `ch`.
    pub zw: Option<Box<[char]>>,
    pub style: Style,
    /// 0 = normal, 1 = wide (takes this cell and the next), 2 = right half of a wide char.
    pub width: u8,
}

impl FCell {
    fn blank() -> FCell {
        FCell {
            ch: ' ',
            ..FCell::default()
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Frame {
    pub cols: u16,
    pub rows: u16,
    pub cells: Vec<FCell>,
    pub cursor: Option<(u16, u16, CursorShape, bool)>,
}

impl Frame {
    #[must_use]
    pub fn new(cols: u16, rows: u16) -> Frame {
        Frame {
            cols,
            rows,
            cells: vec![FCell::blank(); usize::from(cols) * usize::from(rows)],
            cursor: None,
        }
    }

    fn idx(&self, x: u16, y: u16) -> usize {
        usize::from(y) * usize::from(self.cols) + usize::from(x)
    }

    pub fn put(&mut self, x: u16, y: u16, cell: FCell) {
        if x < self.cols && y < self.rows {
            let i = self.idx(x, y);
            self.cells[i] = cell;
        }
    }

    pub fn text(&mut self, x: u16, y: u16, s: &str, style: Style) -> u16 {
        let mut cx = x;
        for ch in s.chars() {
            let w = unicode_width(ch);
            if cx + w > self.cols {
                break;
            }
            self.put(
                cx,
                y,
                FCell {
                    ch,
                    zw: None,
                    style,
                    width: u8::from(w == 2),
                },
            );
            if w == 2 {
                self.put(
                    cx + 1,
                    y,
                    FCell {
                        ch: ' ',
                        zw: None,
                        style,
                        width: 2,
                    },
                );
            }
            cx += w;
        }
        cx
    }

    /// Plain text of a row, for tests and headless screenshots.
    #[must_use]
    pub fn row_text(&self, y: u16) -> String {
        let mut s = String::new();
        for x in 0..self.cols {
            let c = &self.cells[self.idx(x, y)];
            if c.width == 2 {
                continue;
            }
            s.push(c.ch);
            if let Some(zw) = &c.zw {
                s.extend(zw.iter());
            }
        }
        s
    }
}

/// Only the status bar needs a width guess; pane cells carry the emulator's own wide flag.
fn unicode_width(ch: char) -> u16 {
    let c = u32::from(ch);
    let wide = matches!(c,
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0x33FF | 0x3400..=0x4DBF | 0x4E00..=0x9FFF
        | 0xA000..=0xA4CF | 0xAC00..=0xD7A3 | 0xF900..=0xFAFF | 0xFE30..=0xFE4F | 0xFF00..=0xFF60
        | 0xFFE0..=0xFFE6 | 0x1F300..=0x1F64F | 0x1F900..=0x1F9FF | 0x20000..=0x3FFFD);
    if wide { 2 } else { 1 }
}

/// Cells `s` takes in the status bar.
pub(crate) fn str_width(s: &str) -> u16 {
    s.chars().map(unicode_width).fold(0, u16::saturating_add)
}

/// Grid sizes are bounded by the pane rectangle (u16), so saturating never changes a real value.
pub(crate) fn sat_u16(v: usize) -> u16 {
    u16::try_from(v).unwrap_or(u16::MAX)
}

fn sat_u8(v: usize) -> u8 {
    u8::try_from(v).unwrap_or(u8::MAX)
}

fn map_color(c: Color, term: &Term<Collector>) -> Col {
    let colors = term.colors();
    let lookup = |i: usize, fallback: Col| match colors[i] {
        Some(rgb) => Col::Rgb(rgb.r, rgb.g, rgb.b),
        None => fallback,
    };
    match c {
        Color::Spec(rgb) => Col::Rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(i) => lookup(usize::from(i), Col::Idx(i)),
        Color::Named(n) => {
            let n = n as usize;
            match n {
                // Named colours 0..16 are the same slots as indexed 0..16.
                0..=15 => lookup(n, Col::Idx(sat_u8(n))),
                // Dim variants (259..=266) fall back to their base colour; the DIM attribute is kept.
                259..=266 => lookup(n, Col::Idx(sat_u8(n - 259))),
                _ => lookup(n, Col::Default),
            }
        }
    }
}

pub(crate) fn cell_style(cell: &Cell, term: &Term<Collector>) -> Style {
    Style {
        fg: map_color(cell.fg, term),
        bg: map_color(cell.bg, term),
        attrs: map_flags(cell.flags),
    }
}

fn map_flags(f: Flags) -> u16 {
    let mut a = 0;
    for (flag, bit) in [
        (Flags::BOLD, BOLD),
        (Flags::DIM, DIM),
        (Flags::ITALIC, ITALIC),
        (Flags::UNDERLINE, UNDERLINE),
        (Flags::DOUBLE_UNDERLINE, UNDERLINE),
        (Flags::DOTTED_UNDERLINE, UNDERLINE),
        (Flags::DASHED_UNDERLINE, UNDERLINE),
        (Flags::UNDERCURL, UNDERCURL),
        (Flags::INVERSE, INVERSE),
        (Flags::STRIKEOUT, STRIKE),
        (Flags::HIDDEN, HIDDEN),
    ] {
        if f.contains(flag) {
            a |= bit;
        }
    }
    a
}

/// Copies one pane's visible grid (honouring scrollback offset) into `frame` at `rect`.
pub fn draw_pane(frame: &mut Frame, screen: &Screen, rect: Rect, focused: bool) {
    let term = screen.term();
    let grid = term.grid();
    let selection = screen.selection_range();
    let offset = i32::try_from(grid.display_offset()).unwrap_or(i32::MAX);
    let rows = sat_u16(grid.screen_lines()).min(rect.h);
    let cols = sat_u16(grid.columns()).min(rect.w);
    for y in 0..rows {
        let line = Line(i32::from(y) - offset);
        let row = &grid[line];
        for x in 0..cols {
            let cell = &row[Column(usize::from(x))];
            let width = if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                2
            } else if cell.flags.contains(Flags::WIDE_CHAR) {
                // A wide char cut by the pane edge would spill into the border.
                if x + 1 >= cols {
                    frame.put(rect.x + x, rect.y + y, FCell::blank());
                    continue;
                }
                1
            } else {
                0
            };
            let ch = if cell.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) || cell.c == '\0' {
                ' '
            } else {
                cell.c
            };
            let zw = cell
                .zerowidth()
                .filter(|z| !z.is_empty())
                .map(|z| z.to_vec().into_boxed_slice());
            frame.put(
                rect.x + x,
                rect.y + y,
                FCell {
                    ch,
                    zw,
                    style: {
                        let mut st = cell_style(cell, term);
                        if selection
                            .is_some_and(|r| r.contains(Point::new(line, Column(usize::from(x)))))
                        {
                            st.attrs ^= INVERSE;
                        }
                        st
                    },
                    width,
                },
            );
        }
    }
    if offset > 0 {
        let tag = format!("[{}/{}]", offset, grid.history_size());
        let tx = rect.x + rect.w.saturating_sub(sat_u16(tag.len()));
        frame.text(
            tx,
            rect.y,
            &tag,
            Style {
                fg: Col::Idx(0),
                bg: Col::Idx(3),
                attrs: 0,
            },
        );
    }
    if let Some((cx, cy)) = screen.copy_cursor().filter(|_| focused) {
        if cx < rect.w && cy < rect.h {
            frame.cursor = Some((rect.x + cx, rect.y + cy, CursorShape::Block, false));
        }
    } else if focused && offset == 0 && term.mode().contains(TermMode::SHOW_CURSOR) {
        let c = grid.cursor.point;
        let cx = sat_u16(c.column.0);
        let cy = u16::try_from(c.line.0.max(0)).unwrap_or(u16::MAX);
        if cx < rect.w && cy < rect.h {
            let style = term.cursor_style();
            frame.cursor = Some((rect.x + cx, rect.y + cy, style.shape, style.blinking));
        }
    }
}

/// Draws split borders; the parts touching the focused pane are highlighted so focus is visible
/// without stealing a row from the panes.
pub fn draw_borders(frame: &mut Frame, borders: &[(Rect, Split)], focus: Rect) {
    let near = |x: u16, y: u16| {
        x + 1 >= focus.x && x <= focus.x + focus.w && y + 1 >= focus.y && y <= focus.y + focus.h
    };
    for (r, dir) in borders {
        for y in r.y..r.y + r.h {
            for x in r.x..r.x + r.w {
                let ch = match dir {
                    Split::Horizontal => '│',
                    Split::Vertical => '─',
                };
                let fg = if near(x, y) { Col::Idx(6) } else { Col::Idx(8) };
                frame.put(
                    x,
                    y,
                    FCell {
                        ch,
                        zw: None,
                        style: Style {
                            fg,
                            ..Style::default()
                        },
                        width: 0,
                    },
                );
            }
        }
    }
    // Where a horizontal border meets a vertical one, draw a junction so lines read as connected.
    for (r, dir) in borders {
        if *dir != Split::Vertical {
            continue;
        }
        for (x, left) in [(r.x.wrapping_sub(1), true), (r.x + r.w, false)] {
            if x >= frame.cols {
                continue;
            }
            let i = frame.idx(x, r.y);
            if frame.cells[i].ch == '│' {
                frame.cells[i].ch = if left { '├' } else { '┤' };
            }
        }
    }
}

const ZWJ: char = '\u{200d}';

fn is_skin_tone(c: char) -> bool {
    ('\u{1f3fb}'..='\u{1f3ff}').contains(&c)
}

/// Columns covered by the emoji sequence starting at wide cell `x`: one wide cell normally,
/// more when cells are joined by ZWJ or followed by a skin-tone modifier.
fn cluster_span(row: &[FCell], x: usize, end: usize) -> usize {
    let mut j = x;
    while row[j].width == 1 && j + 2 < end && row[j + 2].width == 1 {
        let joined = row[j].zw.as_ref().is_some_and(|z| z.last() == Some(&ZWJ));
        if !(joined || is_skin_tone(row[j + 2].ch)) || row[j + 2].style != row[x].style {
            break;
        }
        j += 2;
    }
    if row[x].width == 1 { j + 2 - x } else { 1 }
}

/// Emoji (unlike CJK, whose width every terminal agrees on) are where an outer terminal and the
/// emulator may disagree on width: symbols and pictographs, or anything with VS16.
fn is_emoji(c: &FCell) -> bool {
    let cp = u32::from(c.ch);
    cp >= 0x1_f000
        || (0x2000..0x2c00).contains(&cp)
        || c.zw.as_ref().is_some_and(|z| z.contains(&'\u{fe0f}'))
}

pub(crate) fn sgr(out: &mut String, s: Style) {
    out.push_str("\x1b[0");
    for (bit, code) in [
        (BOLD, "1"),
        (DIM, "2"),
        (ITALIC, "3"),
        (UNDERLINE, "4"),
        (INVERSE, "7"),
        (HIDDEN, "8"),
        (STRIKE, "9"),
    ] {
        if s.attrs & bit != 0 {
            out.push(';');
            out.push_str(code);
        }
    }
    if s.attrs & UNDERCURL != 0 {
        out.push_str(";4:3");
    }
    let _ = match s.fg {
        Col::Default => Ok(()),
        Col::Idx(i) if i < 8 => write!(out, ";{}", 30 + u16::from(i)),
        Col::Idx(i) if i < 16 => write!(out, ";{}", 90 + u16::from(i) - 8),
        Col::Idx(i) => write!(out, ";38;5;{i}"),
        Col::Rgb(r, g, b) => write!(out, ";38;2;{r};{g};{b}"),
    };
    let _ = match s.bg {
        Col::Default => Ok(()),
        Col::Idx(i) if i < 8 => write!(out, ";{}", 40 + u16::from(i)),
        Col::Idx(i) if i < 16 => write!(out, ";{}", 100 + u16::from(i) - 8),
        Col::Idx(i) => write!(out, ";48;5;{i}"),
        Col::Rgb(r, g, b) => write!(out, ";48;2;{r};{g};{b}"),
    };
    out.push('m');
}

/// Bytes that turn what the outer terminal shows (`prev`) into `next`. `None` = full repaint.
#[must_use]
pub fn diff(prev: Option<&Frame>, next: &Frame) -> String {
    let mut out = String::with_capacity(4096);
    // Synchronized output (DEC 2026): terminals that know it show the frame atomically, others ignore it.
    out.push_str("\x1b[?2026h\x1b[?25l");
    let prev = prev.filter(|p| p.cols == next.cols && p.rows == next.rows);
    if prev.is_none() {
        out.push_str("\x1b[0m\x1b[H\x1b[2J");
    }
    let mut cur_style: Option<Style> = None;
    let cols = usize::from(next.cols);
    for y in 0..next.rows {
        let row = &next.cells[usize::from(y) * cols..(usize::from(y) + 1) * cols];
        let (mut start, end) = match prev {
            None => (0, cols),
            Some(p) => {
                let old = &p.cells[usize::from(y) * cols..(usize::from(y) + 1) * cols];
                let Some(first) = (0..cols).find(|&i| row[i] != old[i]) else {
                    continue;
                };
                let last = (0..cols).rev().find(|&i| row[i] != old[i]).unwrap_or(first);
                let mut s = first;
                // Start on the left half if we would otherwise begin on a right half (old or new).
                while s > 0 && (row[s].width == 2 || old[s].width == 2) {
                    s -= 1;
                }
                let mut e = last + 1;
                while e < cols && (row[e].width == 2 || old[e].width == 2) {
                    e += 1;
                }
                (s, e)
            }
        };
        if start >= end {
            continue;
        }
        if row[start].width == 2 {
            start += 1;
        }
        let _ = write!(out, "\x1b[{};{}H", y + 1, start + 1);
        let mut x = start;
        while x < end {
            let c = &row[x];
            if c.width == 2 {
                // An orphaned right half (its left half lies outside the range): paint a space.
                x += 1;
                continue;
            }
            if cur_style != Some(c.style) {
                sgr(&mut out, c.style);
                cur_style = Some(c.style);
            }
            let span = cluster_span(row, x, end);
            if span > 2 {
                // alacritty gives every code point of a ZWJ / skin-tone sequence its own wide
                // cell; the outer terminal may draw it as one glyph. Blank the whole span first,
                // then write the sequence without cursor moves inside it, so it can join, and
                // jump past the span: right whether the outer terminal joins it or not.
                for _ in 0..span {
                    out.push(' ');
                }
                let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
                let mut i = x;
                while i < x + span {
                    out.push(row[i].ch);
                    if let Some(zw) = &row[i].zw {
                        out.extend(zw.iter());
                    }
                    i += 2;
                }
                x += span;
                if x < end {
                    let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
                }
                continue;
            }
            if c.width == 1 && is_emoji(c) {
                // A terminal that draws this emoji one cell wide would leave the right half as
                // it was, a stale letter beside the icon (#268): clear both cells first.
                let _ = write!(out, "  \x1b[{};{}H", y + 1, x + 1);
            }
            out.push(c.ch);
            if let Some(zw) = &c.zw {
                out.extend(zw.iter());
            }
            if c.width == 1 {
                x += 2;
                // Some terminals disagree with the emulator on emoji width; re-sync the cursor
                // after every wide glyph so one disagreement cannot shift the rest of the row.
                if x < end {
                    let _ = write!(out, "\x1b[{};{}H", y + 1, x + 1);
                }
            } else {
                x += 1;
            }
        }
    }
    out.push_str("\x1b[0m");
    if let Some((x, y, shape, blink)) = next.cursor {
        let code = match (shape, blink) {
            (CursorShape::Underline, true) => 3,
            (CursorShape::Underline, false) => 4,
            (CursorShape::Beam, true) => 5,
            (CursorShape::Beam, false) => 6,
            (_, true) => 1,
            (_, false) => 2,
        };
        let _ = write!(out, "\x1b[{} q\x1b[{};{}H\x1b[?25h", code, y + 1, x + 1);
    }
    out.push_str("\x1b[?2026l");
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unchanged_frame_writes_no_cells() {
        let mut a = Frame::new(10, 2);
        a.text(0, 0, "hello", Style::default());
        let out = diff(Some(&a), &a.clone());
        assert!(!out.contains("hello"));
        assert!(!out.contains("\x1b[1;"));
    }

    #[test]
    fn diff_rewrites_only_changed_range() {
        let mut a = Frame::new(10, 1);
        a.text(0, 0, "hello", Style::default());
        let mut b = a.clone();
        b.text(1, 0, "a", Style::default());
        let out = diff(Some(&a), &b);
        assert!(out.contains("\x1b[1;2H"));
        assert!(out.contains('a'));
        assert!(!out.contains("llo"));
    }

    #[test]
    fn wide_char_change_repaints_from_left_half() {
        let mut a = Frame::new(6, 1);
        a.text(0, 0, "中文", Style::default());
        let mut b = a.clone();
        // Overwrite only the right half of 文 with a narrow char.
        b.put(3, 0, FCell::blank());
        b.cells[2].width = 0;
        b.cells[2].ch = 'x';
        let out = diff(Some(&a), &b);
        assert!(out.contains("\x1b[1;3H"));
    }

    #[test]
    fn zwj_family_is_written_without_cursor_moves_inside() {
        let mut f = Frame::new(12, 1);
        let wide = |ch: char, zw: Option<char>| FCell {
            ch,
            zw: zw.map(|z| vec![z].into_boxed_slice()),
            style: Style::default(),
            width: 1,
        };
        let right = FCell {
            ch: ' ',
            width: 2,
            ..FCell::default()
        };
        f.put(0, 0, wide('👨', Some(ZWJ)));
        f.put(1, 0, right.clone());
        f.put(2, 0, wide('👩', Some(ZWJ)));
        f.put(3, 0, right.clone());
        f.put(4, 0, wide('👧', None));
        f.put(5, 0, right);
        f.text(6, 0, "B", Style::default());
        let out = diff(None, &f);
        assert!(out.contains("👨\u{200d}👩\u{200d}👧"));
        assert!(out.contains("\x1b[1;7HB"));
    }

    #[test]
    fn emoji_clears_both_cells_first_but_cjk_does_not() {
        let mut a = Frame::new(8, 1);
        a.text(0, 0, "xU 在", Style::default());
        let mut b = Frame::new(8, 1);
        b.text(0, 0, "🙋 在", Style::default());
        let out = diff(Some(&a), &b);
        // Two spaces over cols 1-2, back to col 1, then the emoji.
        assert!(out.contains("  \x1b[1;1H🙋"), "{out:?}");
        let mut c = Frame::new(8, 1);
        c.text(0, 0, "中 在", Style::default());
        assert!(!diff(Some(&a), &c).contains("  "));
    }

    #[test]
    fn status_text_counts_cjk_as_two() {
        let mut f = Frame::new(10, 1);
        let end = f.text(0, 0, "中a", Style::default());
        assert_eq!(end, 3);
        assert_eq!(f.row_text(0).trim_end(), "中a");
    }
}
