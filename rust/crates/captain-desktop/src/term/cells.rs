//! What the painter draws, read from the screen once per frame: rows of styled runs with colours
//! resolved to RGB. Platform-free, so the run splitting (wide chars, box drawing, cursor and
//! selection breaks) is tested without a window.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::search::Match;
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
use captain_mux::screen::Screen;

use super::palette::Palette;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[allow(clippy::struct_excessive_bools)] // SGR attributes are independent flags.
pub struct Style {
    pub fg: Rgb,
    pub bg: Rgb,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
}

/// Consecutive cells drawn as one shaped line: same style, all narrow or one wide glyph.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    pub col: u16,
    /// Cells the run covers; a wide glyph covers 2.
    pub cells: u16,
    pub text: String,
    pub style: Style,
    /// Box-drawing and block characters: painted as rectangles so lines join across cells.
    pub boxes: bool,
    /// One glyph across all its cells: a wide character, or an emoji cluster the grid split over
    /// several cells (skin tone, ZWJ family, flag).
    pub glyph: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CursorView {
    pub col: u16,
    pub row: u16,
    pub shape: CursorShape,
    /// The cell under the cursor is the left half of a wide glyph.
    pub wide: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub cols: u16,
    pub rows: u16,
    pub background: Rgb,
    pub lines: Vec<Vec<Run>>,
    pub cursor: Option<CursorView>,
    /// Where the program's cursor is even when hidden: Claude Code hides it and draws its own, but
    /// keeps it at the caret, which is where input-method text and candidates belong.
    pub caret: (u16, u16),
    /// Scrolled back this many lines (0 = live), and how many there are.
    pub scrolled: (usize, usize),
}

fn sat(v: usize) -> u16 {
    u16::try_from(v).unwrap_or(u16::MAX)
}

/// Box drawing (U+2500–257F) and block elements (U+2580–259F).
#[must_use]
pub fn is_box(c: char) -> bool {
    ('\u{2500}'..='\u{259f}').contains(&c)
}

fn color(c: Color, colors: &alacritty_terminal::term::color::Colors, p: &Palette) -> Rgb {
    let slot = |i: usize| colors[i].unwrap_or_else(|| p.indexed(i));
    match c {
        Color::Spec(rgb) => rgb,
        Color::Indexed(i) => slot(usize::from(i)),
        Color::Named(n) => match n as usize {
            i @ 0..=15 => slot(i),
            // Dim variants: the base colour, darkened below via DIM.
            i @ 259..=266 => slot(i - 259),
            _ => match n {
                NamedColor::Background => colors[n as usize].unwrap_or(p.background),
                _ => colors[n as usize].unwrap_or(p.foreground),
            },
        },
    }
}

fn dim(c: Rgb) -> Rgb {
    let f = |v: u8| u8::try_from(u16::from(v) * 2 / 3).unwrap_or(v);
    Rgb {
        r: f(c.r),
        g: f(c.g),
        b: f(c.b),
    }
}

fn style_of(cell: &Cell, colors: &alacritty_terminal::term::color::Colors, p: &Palette) -> Style {
    let f = cell.flags;
    let mut fg_color = cell.fg;
    // Bold on one of the 8 base colours means its bright twin, as in xterm.
    if f.contains(Flags::BOLD)
        && let Color::Named(n) = fg_color
        && (n as usize) < 8
    {
        fg_color = Color::Indexed(u8::try_from(n as usize + 8).unwrap_or(15));
    }
    let mut fg = color(fg_color, colors, p);
    let mut bg = color(cell.bg, colors, p);
    if f.contains(Flags::DIM) {
        fg = dim(fg);
    }
    if f.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
    }
    if f.contains(Flags::HIDDEN) {
        fg = bg;
    }
    Style {
        fg,
        bg,
        bold: f.contains(Flags::BOLD),
        italic: f.contains(Flags::ITALIC),
        underline: f.intersects(Flags::ALL_UNDERLINES),
        strike: f.contains(Flags::STRIKEOUT),
    }
}

/// Cells drawn differently on top of the program's own styling.
#[derive(Debug, Default, Clone)]
pub struct Marks {
    pub found: Vec<Match>,
    pub current: Option<Match>,
    /// The link under the pointer (underlined).
    pub link: Option<Match>,
}

impl Marks {
    fn apply(&self, at: Point, style: &mut Style, p: &Palette) {
        if self.current.as_ref().is_some_and(|m| m.contains(&at)) {
            style.bg = p.found_current;
        } else if self.found.iter().any(|m| m.contains(&at)) {
            style.bg = p.found;
        }
        if self.link.as_ref().is_some_and(|m| m.contains(&at)) {
            style.underline = true;
        }
    }
}

/// Reads the visible screen (scrollback view included). `show_cursor` is false for an unfocused
/// pane or while composing with the input method (the preedit draws its own caret).
#[must_use]
pub fn frame(screen: &Screen, p: &Palette, show_cursor: bool) -> Frame {
    frame_marked(screen, p, show_cursor, &Marks::default())
}

/// `frame`, with search matches and the hovered link drawn.
#[must_use]
pub fn frame_marked(screen: &Screen, p: &Palette, show_cursor: bool, marks: &Marks) -> Frame {
    let term = screen.term();
    let grid = term.grid();
    let colors = term.colors();
    let selection = screen.selection_range();
    let offset = grid.display_offset();
    let off = i32::try_from(offset).unwrap_or(i32::MAX);
    let (cols, rows) = (grid.columns(), grid.screen_lines());
    let cursor = grid.cursor.point;
    let cursor_on = show_cursor && offset == 0 && term.mode().contains(TermMode::SHOW_CURSOR);
    let mut lines = Vec::with_capacity(rows);
    for y in 0..rows {
        let line = Line(i32::try_from(y).unwrap_or(i32::MAX) - off);
        let row = &grid[line];
        let mut runs: Vec<Run> = Vec::new();
        let mut taken = false;
        for x in 0..cols {
            let cell = &row[Column(x)];
            if std::mem::take(&mut taken)
                || cell
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let wide = cell.flags.contains(Flags::WIDE_CHAR);
            let mut style = style_of(cell, colors, p);
            let at = Point::new(line, Column(x));
            marks.apply(at, &mut style, p);
            if selection.is_some_and(|r| r.contains(at)) {
                style.bg = p.selection;
            }
            let (ch, text) = cell_text(cell);
            if let Some(last) = runs.last_mut()
                && joins_cluster(&last.text, ch)
            {
                last.text.push_str(&text);
                last.cells += if wide { 2 } else { 1 };
                last.glyph = true;
                continue;
            }
            // Emoji presentation (VS16, ❤️ ⚠️): alacritty gives it one cell, but the program
            // counted two and left a blank after it. Draw it across both, at full size.
            let next = (x + 1 < cols).then(|| &row[Column(x + 1)]);
            if !wide
                && text.contains('\u{fe0f}')
                && next.is_some_and(|n| is_blank(n, style, colors, p))
            {
                runs.push(Run {
                    col: sat(x),
                    cells: 2,
                    text,
                    style,
                    boxes: false,
                    glyph: true,
                });
                taken = true;
                continue;
            }
            let boxes = is_box(ch);
            // Wide glyphs and the cursor cell stand alone, so each lands exactly on its cells.
            let alone = wide
                || is_regional(ch)
                || (cursor_on && cursor.line == line && cursor.column.0 == x);
            let cells = if wide { 2 } else { 1 };
            match runs.last_mut() {
                Some(last)
                    if !alone
                        && !last.glyph
                        && last.style == style
                        && last.boxes == boxes
                        && last.text.chars().count() == usize::from(last.cells)
                        && !last_is_alone(last, cursor_on, cursor, line) =>
                {
                    last.text.push_str(&text);
                    last.cells += 1;
                }
                _ => runs.push(Run {
                    col: sat(x),
                    cells,
                    text,
                    style,
                    boxes,
                    glyph: wide,
                }),
            }
        }
        lines.push(runs);
    }
    let cursor_view = cursor_on.then(|| cursor_view(screen));
    Frame {
        cols: sat(cols),
        rows: sat(rows),
        background: colors[NamedColor::Background as usize].unwrap_or(p.background),
        lines,
        cursor: cursor_view,
        caret: (
            sat(cursor.column.0),
            u16::try_from(cursor.line.0.max(0)).unwrap_or(u16::MAX),
        ),
        scrolled: (offset, grid.history_size()),
    }
}

/// The cell's character (a space for NUL, and for a tab: the cells it skipped are drawn
/// themselves, and the font's own tab pushed what follows out of its columns) and its text with zero-width marks.
fn cell_text(cell: &Cell) -> (char, String) {
    let ch = if matches!(cell.c, '\0' | '\t') {
        ' '
    } else {
        cell.c
    };
    let mut text = ch.to_string();
    if let Some(zw) = cell.zerowidth() {
        text.extend(zw.iter());
    }
    (ch, text)
}

fn cursor_view(screen: &Screen) -> CursorView {
    let term = screen.term();
    let cursor = term.grid().cursor.point;
    CursorView {
        col: sat(cursor.column.0),
        row: u16::try_from(cursor.line.0.max(0)).unwrap_or(u16::MAX),
        shape: term.cursor_style().shape,
        wide: term.grid()[cursor].flags.contains(Flags::WIDE_CHAR),
    }
}

/// A plain space with the same background as `style`: room a wide glyph may spill into.
fn is_blank(
    cell: &Cell,
    style: Style,
    colors: &alacritty_terminal::term::color::Colors,
    p: &Palette,
) -> bool {
    matches!(cell.c, ' ' | '\0')
        && cell.zerowidth().is_none()
        && !cell.flags.intersects(Flags::WIDE_CHAR | Flags::INVERSE)
        && style_of(cell, colors, p).bg == style.bg
}

/// Whether a run is drawn with the colour emoji font. The text font has monochrome glyphs for
/// some emoji (⚡ ⭐ ✅ ☕) and would win over the emoji font's fallback, so a wide symbol from
/// the emoji-presentation blocks, or anything asking for emoji presentation (VS16), names it.
#[must_use]
pub fn wants_emoji_font(run: &Run) -> bool {
    let Some(first) = run.text.chars().next() else {
        return false;
    };
    run.glyph
        && (run.text.contains('\u{fe0f}')
            || ('\u{231a}'..='\u{2bff}').contains(&first)
            || first >= '\u{1f000}')
}

fn is_regional(c: char) -> bool {
    ('\u{1f1e6}'..='\u{1f1ff}').contains(&c)
}

/// Whether `ch` continues the emoji cluster that `prev` (a run's text) ends with. alacritty gives
/// each of these its own cell; drawn apart they show as 👍 + a colour square, three faces for a
/// family, or "CN" boxes for 🇨🇳.
fn joins_cluster(prev: &str, ch: char) -> bool {
    let Some(last) = prev.chars().last() else {
        return false;
    };
    if last == '\u{200d}' {
        return true;
    }
    if ('\u{1f3fb}'..='\u{1f3ff}').contains(&ch) {
        return !last.is_ascii();
    }
    is_regional(ch) && prev.chars().rev().take_while(|c| is_regional(*c)).count() % 2 == 1
}

fn last_is_alone(last: &Run, cursor_on: bool, cursor: Point, line: Line) -> bool {
    cursor_on && cursor.line == line && usize::from(last.col) == cursor.column.0 && last.cells == 1
}

#[cfg(test)]
mod tests;
