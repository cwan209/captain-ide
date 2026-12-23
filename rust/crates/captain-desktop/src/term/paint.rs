//! Paints one pane: backgrounds merged per run, text shaped per run, box drawing as rectangles,
//! cursor and input-method preedit. Glyph placement follows herdr-app's rule (Apache-2.0): every
//! glyph must land on its own cell, so only ASCII stretches of a monospace font are shaped as one
//! line; any other character is shaped alone and placed at its column (fallback fonts for CJK,
//! emoji and symbols have their own advances).

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use alacritty_terminal::vte::ansi::{CursorShape, Rgb};
use gpui_kit::{
    App, BorderStyle, Bounds, FontStyle, FontWeight, Hsla, PathBuilder, Pixels, Point,
    SharedString, Size, StrikethroughStyle, TextAlign, TextRun, UnderlineStyle, Window, fill, font,
    outline, point, px, rgb, size,
};
use unicode_width::UnicodeWidthStr;

use super::boxes;
use super::cells::{self, Run};
use super::pane::Shared;

/// At the app's normal text size, where a rem is 16 px.
const FONT_SIZE: f32 = 13.0;
/// An ended screen's text shrinks to fit down to this; below it nobody could read it.
const MIN_FONT_SIZE: f32 = 8.0;
const LINE_HEIGHT: f32 = 1.3;

#[cfg(target_os = "macos")]
const FAMILY: &str = "Menlo";
#[cfg(not(target_os = "macos"))]
const FAMILY: &str = "DejaVu Sans Mono";
/// Text asking for emoji presentation (VS16: ❤️ ⚠️) is shaped with the colour emoji font: the
/// monospace font, or its first fallback, often has a plain text glyph for the base character.
#[cfg(target_os = "macos")]
const EMOJI: &str = "Apple Color Emoji";
#[cfg(not(target_os = "macos"))]
const EMOJI: &str = "Noto Color Emoji";

pub struct Prepared {
    shared: Rc<RefCell<Shared>>,
    origin: Point<Pixels>,
    frame: cells::Frame,
    cell: Size<Pixels>,
    font_size: f32,
    focused: bool,
    started: Instant,
}

fn hsla(c: Rgb) -> Hsla {
    rgb((u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b)).into()
}

fn cell_size(font_size: f32, window: &Window) -> Size<Pixels> {
    let ts = window.text_system();
    let id = ts.resolve_font(&font(FAMILY));
    let w = ts
        .advance(id, px(font_size), 'm')
        .map_or(px(font_size * 0.6), |s| s.width);
    // Whole device pixels, so rows tile without seams.
    let scale = window.scale_factor();
    let h = (font_size * LINE_HEIGHT * scale).round() / scale;
    size(w, px(h))
}

/// The person's text size, in half points as [`fitting`]'s.
fn full_size(window: &Window) -> f32 {
    (FONT_SIZE * f32::from(window.rem_size()) / 16. * 2.).round() / 2.
}

/// The largest text size up to `full` (whose cells are `cell`) at which `drawn` cells fit in `room`.
fn fitting(drawn: (u16, u16), full: f32, cell: Size<Pixels>, room: Size<Pixels>) -> f32 {
    let wide = f32::from(room.width) / (f32::from(cell.width) * f32::from(drawn.0));
    let high = f32::from(room.height) / (f32::from(cell.height) * f32::from(drawn.1));
    // Half points: the glyph cache keeps few sizes while a pane is dragged.
    let size = (full * wide.min(high) * 2.0).floor() / 2.0;
    size.clamp(MIN_FONT_SIZE, full)
}

/// Smaller than this, the pane is still being laid out: no attach, no resize.
const MIN_COLS: u16 = 20;
const MIN_ROWS: u16 = 4;

/// The same for the person's own shell, which a split makes narrow for good: kept from starting, it
/// was a pane that took no keys and did not say why (12/23).
const OWN_MIN: (u16, u16) = (8, 2);

#[must_use]
const fn usable(cols: u16, rows: u16, own: bool) -> bool {
    let (min_cols, min_rows) = if own { OWN_MIN } else { (MIN_COLS, MIN_ROWS) };
    cols >= min_cols && rows >= min_rows
}

/// Fits the screen to the bounds (resizing the program's pty when the cell count changed) and reads
/// the frame to paint.
pub fn prepaint(
    shared: &Rc<RefCell<Shared>>,
    bounds: Bounds<Pixels>,
    focused: bool,
    window: &mut Window,
    _cx: &mut App,
) -> Prepared {
    let started = Instant::now();
    let full = full_size(window);
    let mut cell = cell_size(full, window);
    let mut font_size = full;
    let mut sh = shared.borrow_mut();
    if let Some(drawn) = sh.drawn {
        font_size = fitting(drawn, full, cell, bounds.size);
        cell = cell_size(font_size, window);
    }
    sh.origin = bounds.origin;
    sh.cell = cell;
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fit =
        |avail: Pixels, unit: Pixels| (f32::from(avail) / f32::from(unit)).floor().max(1.0) as u16;
    let (cols, rows) = (
        fit(bounds.size.width, cell.width).max(2),
        fit(bounds.size.height, cell.height),
    );
    // Cells cut off by a resize are gone for good; ones past the edge come back with the width.
    let cols = sh.drawn.map_or(cols, |(drawn, _)| cols.max(drawn));
    // A first layout can hand the pane a sliver (a tab not yet shown, a flex row before it grows).
    // Attaching or resizing at that size shrinks the run's own pty and screen, which every client
    // shares: a quiet program then shows nothing until it prints again (#562).
    let usable = usable(cols, rows, sh.own);
    if usable {
        sh.connect_at(cols, rows);
    }
    if usable && sh.screen.size() != (cols, rows) {
        sh.screen.resize(cols, rows);
        if let Some(s) = &sh.source {
            s.resize(cols, rows);
        }
    }
    let show_cursor = focused && sh.marked.is_none();
    let shm = &mut *sh;
    let marks = cells::Marks {
        found: shm.search.visible(&shm.screen),
        current: shm.search.current.clone(),
        link: shm.link.clone(),
    };
    let frame = cells::frame_marked(&shm.screen, &shm.palette, true, &marks);
    let mut frame = frame;
    if !show_cursor && let Some(c) = frame.cursor.as_mut() {
        // Unfocused panes keep a hollow cursor; composing hides it under the preedit.
        if sh.marked.is_some() {
            frame.cursor = None;
        } else {
            c.shape = CursorShape::HollowBlock;
        }
    }
    drop(sh);
    Prepared {
        shared: Rc::clone(shared),
        origin: bounds.origin,
        frame,
        cell,
        font_size,
        focused,
        started,
    }
}

fn text_run(len: usize, run: &Run, color: Hsla) -> TextRun {
    let mut f = font(if super::cells::wants_emoji_font(run) {
        EMOJI
    } else {
        FAMILY
    });
    if run.style.bold {
        f.weight = FontWeight::BOLD;
    }
    if run.style.italic {
        f.style = FontStyle::Italic;
    }
    TextRun {
        len,
        font: f,
        color,
        background_color: None,
        underline: run.style.underline.then(|| UnderlineStyle {
            thickness: px(1.),
            color: Some(color),
            wavy: false,
        }),
        strikethrough: run.style.strike.then(|| StrikethroughStyle {
            thickness: px(1.),
            color: Some(color),
        }),
    }
}

/// Shapes `text` and paints it in `slot` (one row high), centred when narrower than the slot; a
/// zero-width slot means "as wide as it shapes" (ASCII stretches).
fn paint_text(
    text: &str,
    run: &Run,
    color: Hsla,
    (slot, font_size): (Bounds<Pixels>, f32),
    window: &mut Window,
    cx: &mut App,
) {
    let shape = |font_size: Pixels, window: &mut Window| {
        window.text_system().shape_line(
            SharedString::from(text.to_owned()),
            font_size,
            &[text_run(text.len(), run, color)],
            None,
        )
    };
    let mut line = shape(px(font_size), window);
    let room = slot.size.width;
    // A glyph wider than its cells (an emoji the grid counts as narrow, ⚠️) would cover its
    // neighbour: shrink it to fit instead.
    if room > px(0.) && line.width > room * 1.1 {
        line = shape(px(font_size) * (room / line.width), window);
    }
    let dx = if line.width < room {
        (room - line.width) / 2.0
    } else {
        px(0.)
    };
    let _ = line.paint(
        point(slot.origin.x + dx, slot.origin.y),
        slot.size.height,
        TextAlign::Left,
        None,
        window,
        cx,
    );
}

/// ╭╮╰╯ as a quarter curve whose straight ends sit exactly where ─ and │ in the next cells run
/// (the same snapped 1 px line), so a rounded box closes without a step.
fn paint_rounded(
    [_, right, _, down]: [bool; 4],
    origin: Point<Pixels>,
    cell: Size<Pixels>,
    color: Hsla,
    window: &mut Window,
) {
    let scale = window.scale_factor();
    let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
    let dot = px(1.0 / scale);
    // Centre of the 1 px line the straight pieces paint (their top/left edge is snapped).
    let cx = snap(origin.x + cell.width / 2.0 - dot / 2.0) + dot / 2.0;
    let cy = snap(origin.y + cell.height / 2.0 - dot / 2.0) + dot / 2.0;
    let rad = (cell.width / 2.0).min(cell.height / 2.0);
    let (hx, sx) = if right {
        (origin.x + cell.width, 1.0)
    } else {
        (origin.x, -1.0)
    };
    let (vy, sy) = if down {
        (origin.y + cell.height, 1.0)
    } else {
        (origin.y, -1.0)
    };
    let mut path = PathBuilder::stroke(dot);
    path.move_to(point(cx, vy));
    path.line_to(point(cx, cy + rad * sy));
    path.curve_to(point(cx + rad * sx, cy), point(cx, cy));
    path.line_to(point(hx, cy));
    if let Ok(path) = path.build() {
        window.paint_path(path, color);
    }
}

/// The slot `cells` wide at column `col` of the row whose top is `top`.
fn slot(p: &Prepared, col: u16, top: Pixels, cells: f32) -> Bounds<Pixels> {
    Bounds::new(
        point(p.origin.x + p.cell.width * f32::from(col), top),
        size(p.cell.width * cells, p.cell.height),
    )
}

fn paint_run(run: &Run, y: Pixels, p: &Prepared, color: Hsla, window: &mut Window, cx: &mut App) {
    let cell = p.cell;
    if run.boxes {
        for (i, ch) in run.text.chars().enumerate() {
            let col = run.col + u16::try_from(i).unwrap_or(u16::MAX);
            let origin = slot(p, col, y, 1.0).origin;
            if let Some(arms) = boxes::rounded(ch) {
                paint_rounded(arms, origin, cell, color, window);
                continue;
            }
            match boxes::rects(ch, f32::from(cell.width), f32::from(cell.height)) {
                Some(rects) => {
                    let scale = window.scale_factor();
                    // Whole device pixels: a 1 px line on a half pixel rasterises to nothing.
                    let snap = |v: Pixels| px((f32::from(v) * scale).round() / scale);
                    let dot = px(1.0 / scale);
                    for r in rects {
                        // Snap both edges, so neighbouring cells' lines meet exactly.
                        let x0 = snap(origin.x + cell.width * r.x);
                        let y0 = snap(origin.y + cell.height * r.y);
                        let x1 = snap(origin.x + cell.width * (r.x + r.w)).max(x0 + dot);
                        let y1 = snap(origin.y + cell.height * (r.y + r.h)).max(y0 + dot);
                        let b = Bounds::new(point(x0, y0), size(x1 - x0, y1 - y0));
                        window.paint_quad(fill(b, color.opacity(r.alpha)));
                    }
                }
                None => paint_text(
                    &ch.to_string(),
                    run,
                    color,
                    (slot(p, col, y, 1.0), p.font_size),
                    window,
                    cx,
                ),
            }
        }
        return;
    }
    if run.glyph {
        let cells = f32::from(run.cells);
        paint_text(
            &run.text,
            run,
            color,
            (slot(p, run.col, y, cells), p.font_size),
            window,
            cx,
        );
        return;
    }
    // ASCII stretches shape together; everything else alone, on its own cell.
    let mut start: Option<(u16, usize)> = None;
    let flush = |from: Option<(u16, usize)>, end: usize, window: &mut Window, cx: &mut App| {
        if let Some((col, b)) = from {
            let seg = &run.text[b..end];
            if !seg.trim_end().is_empty() || run.style.underline || run.style.strike {
                paint_text(
                    seg,
                    run,
                    color,
                    (slot(p, col, y, 0.0), p.font_size),
                    window,
                    cx,
                );
            }
        }
    };
    let mut col = run.col;
    for (b, ch) in run.text.char_indices() {
        if ch.is_ascii() {
            if start.is_none() {
                start = Some((col, b));
            }
        } else {
            flush(start.take(), b, window, cx);
            if !ch.is_whitespace() {
                let s = &run.text[b..b + ch.len_utf8()];
                paint_text(
                    s,
                    run,
                    color,
                    (slot(p, col, y, 1.0), p.font_size),
                    window,
                    cx,
                );
            }
        }
        if UnicodeWidthStr::width(ch.encode_utf8(&mut [0u8; 4]) as &str) > 0 {
            col += 1;
        }
    }
    flush(start, run.text.len(), window, cx);
}

pub fn paint(prep: &Prepared, bounds: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    let frame = &prep.frame;
    let cell = prep.cell;
    let origin = bounds.origin;
    window.paint_quad(fill(bounds, hsla(frame.background)));
    for (row, runs) in frame.lines.iter().enumerate() {
        let top = origin.y + cell.height * f32::from(u16::try_from(row).unwrap_or(u16::MAX));
        // Backgrounds first, merged across runs of one colour.
        let mut i = 0;
        while i < runs.len() {
            let bg = runs[i].style.bg;
            let mut j = i;
            while j + 1 < runs.len() && runs[j + 1].style.bg == bg {
                j += 1;
            }
            if bg != frame.background {
                let x = origin.x + cell.width * f32::from(runs[i].col);
                let w = cell.width * f32::from(runs[j].col + runs[j].cells - runs[i].col);
                window.paint_quad(fill(
                    Bounds::new(point(x, top), size(w, cell.height)),
                    hsla(bg),
                ));
            }
            i = j + 1;
        }
        for run in runs {
            paint_run(run, top, prep, hsla(run.style.fg), window, cx);
        }
    }
    paint_cursor(prep, origin, window, cx);
    paint_preedit(prep, origin, window, cx);
    if frame.scrolled.0 > 0 {
        let tag = format!("[{}/{}]", frame.scrolled.0, frame.scrolled.1);
        let line = window.text_system().shape_line(
            tag.clone().into(),
            px(prep.font_size),
            &[TextRun {
                len: tag.len(),
                font: font(FAMILY),
                color: hsla(frame.background),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        let at = point(origin.x + bounds.size.width - line.width, origin.y);
        // `paint` draws the glyphs only: without a ground of its own the tag was dark on dark.
        let ground = hsla(prep.shared.borrow().palette.foreground);
        window.paint_quad(fill(Bounds::new(at, size(line.width, cell.height)), ground));
        let _ = line.paint(at, cell.height, TextAlign::Left, None, window, cx);
    }
    let mut sh = prep.shared.borrow_mut();
    sh.perf.paint.push(prep.started.elapsed());
    if sh.perf.answered
        && let Some(at) = sh.perf.key_at.take()
    {
        sh.perf.echo.push(at.elapsed());
        sh.perf.answered = false;
    }
}

fn paint_cursor(p: &Prepared, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let Some(c) = p.frame.cursor else { return };
    let cell = p.cell;
    let at = point(
        origin.x + cell.width * f32::from(c.col),
        origin.y + cell.height * f32::from(c.row),
    );
    let w = cell.width * if c.wide { 2.0 } else { 1.0 };
    let color = hsla(p.shared.borrow().palette.cursor);
    match c.shape {
        CursorShape::Beam => {
            window.paint_quad(fill(Bounds::new(at, size(px(2.), cell.height)), color));
        }
        CursorShape::Underline => window.paint_quad(fill(
            Bounds::new(point(at.x, at.y + cell.height - px(2.)), size(w, px(2.))),
            color,
        )),
        CursorShape::HollowBlock => window.paint_quad(outline(
            Bounds::new(at, size(w, cell.height)),
            color,
            BorderStyle::Solid,
        )),
        CursorShape::Hidden => {}
        CursorShape::Block => {
            window.paint_quad(fill(Bounds::new(at, size(w, cell.height)), color));
            // The character under a block cursor, in the background colour.
            let under = p.frame.lines.get(usize::from(c.row)).and_then(|runs| {
                runs.iter().find_map(|r| {
                    let start = r.col;
                    let mut col = start;
                    for ch in r.text.chars() {
                        if col == c.col {
                            return Some((ch, r));
                        }
                        col += if r.cells == 2 { 2 } else { 1 };
                    }
                    None
                })
            });
            if let Some((ch, run)) = under
                && !ch.is_whitespace()
            {
                let cells = if c.wide { 2.0 } else { 1.0 };
                let under = Bounds::new(at, size(cell.width * cells, cell.height));
                paint_text(
                    &ch.to_string(),
                    run,
                    hsla(p.frame.background),
                    (under, p.font_size),
                    window,
                    cx,
                );
            }
        }
    }
    let _ = p.focused;
}

/// Input-method composition at the caret: underlined on a tinted background, never sent until
/// the input method commits it.
fn paint_preedit(p: &Prepared, origin: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let sh = p.shared.borrow();
    let Some(text) = sh.marked.clone() else {
        return;
    };
    let (fg, bg) = (hsla(sh.palette.foreground), hsla(sh.palette.preedit_bg));
    drop(sh);
    let cell = p.cell;
    let (col, row) = p.frame.caret;
    let at = point(
        origin.x + cell.width * f32::from(col),
        origin.y + cell.height * f32::from(row),
    );
    #[allow(clippy::cast_precision_loss)]
    let cells = UnicodeWidthStr::width(text.as_str()) as f32;
    window.paint_quad(fill(
        Bounds::new(at, size(cell.width * cells, cell.height)),
        bg,
    ));
    let mut col_x = at.x;
    for ch in text.chars() {
        let w = UnicodeWidthStr::width(ch.encode_utf8(&mut [0u8; 4]) as &str);
        #[allow(clippy::cast_precision_loss)]
        let wf = w as f32;
        let run = Run {
            col: 0,
            cells: 1,
            text: String::new(),
            style: cells::Style {
                underline: true,
                ..cells::Style::default()
            },
            boxes: false,
            glyph: false,
        };
        let glyph = Bounds::new(point(col_x, at.y), size(cell.width * wf, cell.height));
        paint_text(&ch.to_string(), &run, fg, (glyph, p.font_size), window, cx);
        col_x += cell.width * wf;
    }
}
