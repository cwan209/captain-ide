//! A headless terminal: one `alacritty_terminal` plus the bookkeeping every user of it needs
//! (replies owed to the program, title, bell, a serialisable snapshot). The daemon keeps
//! one per run and the desktop app one per pane, so both see the same emulation.

use std::fmt::Write as _;
use std::sync::{Arc, Mutex, PoisonError};

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionRange, SelectionType};
use alacritty_terminal::term::cell::{Cell, Flags};
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::vte::ansi::{CursorShape, Processor, Rgb};

use crate::status::{self, Osc7501, ProgramStatus};
use crate::style::{Style, cell_style, sgr};

mod conversation;

/// The answer to a program that asks for the default colours.
const FOREGROUND: Rgb = Rgb {
    r: 0xe5,
    g: 0xe5,
    b: 0xe5,
};
const BACKGROUND: Rgb = Rgb { r: 0, g: 0, b: 0 };

/// The largest screen side, as in the daemon's attach schema: a screen allocates cols x rows
/// cells, so an unbounded size from a client could exhaust memory.
const MAX_SIZE: u16 = 1000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Title {
    Set(String),
    Reset,
}

#[derive(Default, Debug)]
struct Pending {
    reply: Vec<u8>,
    title: Option<Title>,
    bell: bool,
    clipboard: Option<String>,
}

/// Collects what the emulator reports while parsing; `Screen::write` hands it back.
#[derive(Clone, Debug)]
pub struct Collector {
    pending: Arc<Mutex<Pending>>,
    size: Arc<Mutex<(u16, u16)>>,
}

impl Collector {
    fn with<R>(&self, f: impl FnOnce(&mut Pending) -> R) -> R {
        let mut p = self.pending.lock().unwrap_or_else(PoisonError::into_inner);
        f(&mut p)
    }
}

impl EventListener for Collector {
    fn send_event(&self, event: TermEvent) {
        match event {
            TermEvent::PtyWrite(s) => self.with(|p| p.reply.extend_from_slice(s.as_bytes())),
            TermEvent::ColorRequest(index, fmt) => {
                let rgb = match index {
                    257 => BACKGROUND,
                    256 | 258 => FOREGROUND,
                    i => xterm_color(i),
                };
                let s = fmt(rgb);
                self.with(|p| p.reply.extend_from_slice(s.as_bytes()));
            }
            TermEvent::TextAreaSizeRequest(fmt) => {
                let (cols, rows) = *self.size.lock().unwrap_or_else(PoisonError::into_inner);
                let s = fmt(WindowSize {
                    num_lines: rows,
                    num_cols: cols,
                    cell_width: 8,
                    cell_height: 16,
                });
                self.with(|p| p.reply.extend_from_slice(s.as_bytes()));
            }
            TermEvent::Title(t) => self.with(|p| p.title = Some(Title::Set(t))),
            TermEvent::ResetTitle => self.with(|p| p.title = Some(Title::Reset)),
            TermEvent::Bell => self.with(|p| p.bell = true),
            // OSC 52 store only; a program never gets to read the clipboard back.
            TermEvent::ClipboardStore(_, text) if text.len() <= MAX_CLIPBOARD => {
                self.with(|p| p.clipboard = Some(text));
            }
            _ => {}
        }
    }
}

/// The xterm 256-colour palette, for programs that query an entry nobody set.
pub(crate) fn xterm_color(i: usize) -> Rgb {
    const BASE: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (205, 0, 0),
        (0, 205, 0),
        (205, 205, 0),
        (0, 0, 238),
        (205, 0, 205),
        (0, 205, 205),
        (229, 229, 229),
        (127, 127, 127),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (92, 92, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    let (r, g, b) = match i {
        0..=15 => BASE[i],
        16..=231 => {
            let n = i - 16;
            let level = |v: usize| {
                if v == 0 {
                    0
                } else {
                    u8::try_from(55 + v * 40).unwrap_or(255)
                }
            };
            (level(n / 36), level((n / 6) % 6), level(n % 6))
        }
        232..=255 => {
            let v = u8::try_from(8 + (i - 232) * 10).unwrap_or(255);
            (v, v, v)
        }
        _ => (0, 0, 0),
    };
    Rgb { r, g, b }
}

#[derive(Debug, Clone, Copy)]
struct Size {
    cols: u16,
    rows: u16,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        usize::from(self.rows)
    }
    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }
    fn columns(&self) -> usize {
        usize::from(self.cols)
    }
}

/// Where the byte stream is, so a keyframe is only cut between complete sequences and characters.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum ParseState {
    #[default]
    Ground,
    Esc,
    /// Inside CSI (after ESC [ or 0x9b).
    Csi,
    /// Inside a string (OSC, DCS, SOS, PM, APC) ending at BEL or ST.
    Str,
    /// ESC seen inside a string: `\` ends it.
    StrEsc,
    /// Inside a UTF-8 character with this many continuation bytes left.
    Utf8(u8),
}

impl ParseState {
    fn step(self, b: u8) -> ParseState {
        use ParseState::{Csi, Esc, Ground, Str, StrEsc, Utf8};
        match self {
            Utf8(n) if b & 0xc0 == 0x80 => {
                if n <= 1 {
                    ParseState::Ground
                } else {
                    Utf8(n - 1)
                }
            }
            Ground | Utf8(_) => match b {
                0x1b => Esc,
                0xc2..=0xdf => Utf8(1),
                0xe0..=0xef => Utf8(2),
                0xf0..=0xf4 => Utf8(3),
                _ => ParseState::Ground,
            },
            Esc => match b {
                b'[' => Csi,
                b']' | b'P' | b'X' | b'^' | b'_' => Str,
                // Intermediates (ESC ( B, ESC # 8, …) keep us in the escape.
                0x20..=0x2f | 0x1b => Esc,
                _ => ParseState::Ground,
            },
            Csi => match b {
                0x40..=0x7e => ParseState::Ground,
                0x1b => Esc,
                _ => Csi,
            },
            Str => match b {
                0x07 => ParseState::Ground,
                0x1b => StrEsc,
                _ => Str,
            },
            // ESC then anything but `\` ends the string and starts a new escape, as in vte;
            // treating it as part of the body would let a nested OSC ride along.
            StrEsc => match b {
                b'\\' => ParseState::Ground,
                _ => Esc.step(b),
            },
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cursor {
    pub row: u16,
    pub col: u16,
}

/// The visible screen as text, for status detection and tests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probe {
    pub lines: Vec<String>,
    pub cursor: Cursor,
    pub cols: u16,
    pub rows: u16,
}

/// What parsing produced besides the screen itself.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Output {
    /// Bytes the program is owed (device attributes, cursor reports, colour answers). Write them
    /// back to its pty, or programs that query at start-up (Claude Code does) wait for nothing.
    pub reply: Vec<u8>,
    pub title: Option<Title>,
    pub bell: bool,
    /// Desktop notifications the program sent (OSC 9 / 99 / 777, which the emulator does not
    /// act on), as complete sequences to pass on to the real terminal.
    pub notify: Vec<Vec<u8>>,
    /// OSC 7501 status reports, in order (the probe is answered in `reply`).
    pub status: Vec<ProgramStatus>,
    /// Text the program put on the clipboard (OSC 52), at most `MAX_CLIPBOARD` bytes. Only a
    /// client the person is looking at (the desktop pane) should act on it.
    pub clipboard: Option<String>,
}

pub const MAX_CLIPBOARD: usize = 1024 * 1024;

/// Longest OSC we keep while looking for notifications; longer ones (clipboard images) are not
/// notifications and are only skipped.
const MAX_OSC: usize = 4096;

pub struct Screen {
    term: Term<Collector>,
    parser: Processor,
    collector: Collector,
    ground: ParseState,
    /// Body of the OSC being parsed, while it may still be a notification.
    osc: Option<Vec<u8>>,
    cols: u16,
    rows: u16,
}

impl std::fmt::Debug for Screen {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Screen")
            .field("cols", &self.cols)
            .field("rows", &self.rows)
            .finish_non_exhaustive()
    }
}

impl Screen {
    #[must_use]
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Screen {
        let cols = cols.clamp(2, MAX_SIZE);
        let rows = rows.clamp(1, MAX_SIZE);
        let collector = Collector {
            pending: Arc::default(),
            size: Arc::new(Mutex::new((cols, rows))),
        };
        let config = Config {
            scrolling_history: scrollback,
            kitty_keyboard: true,
            ..Config::default()
        };
        Screen {
            term: Term::new(config, &Size { cols, rows }, collector.clone()),
            parser: Processor::new(),
            collector,
            ground: ParseState::Ground,
            osc: None,
            cols,
            rows,
        }
    }

    pub fn write(&mut self, bytes: &[u8]) -> Output {
        let mut notify = Vec::new();
        let mut status = Vec::new();
        // Bytes up to here went to the emulator. An OSC 7501 probe's answer must reach the program
        // before the device-attributes reply that follows the probe, so the emulator is fed in
        // pieces cut after each probe.
        let mut fed = 0;
        for (i, &b) in bytes.iter().enumerate() {
            let prev = self.ground;
            self.ground = prev.step(b);
            let done = match (prev, self.ground) {
                (ParseState::Esc, ParseState::Str) => {
                    self.osc = (b == b']').then(Vec::new);
                    None
                }
                (ParseState::StrEsc, next) => {
                    let body = self.osc.take();
                    if next == ParseState::Str {
                        // The ESC dropped the old string and began a new one.
                        self.osc = (b == b']').then(Vec::new);
                    }
                    body.filter(|_| b == b'\\')
                }
                (ParseState::Str, ParseState::Ground) => self.osc.take(),
                (ParseState::Str, ParseState::Str) => {
                    if let Some(body) = &mut self.osc {
                        if body.len() < MAX_OSC {
                            body.push(b);
                        } else {
                            self.osc = None;
                        }
                    }
                    None
                }
                _ => None,
            };
            let Some(body) = done else { continue };
            notify.extend(notification(&body));
            match status::parse(&body) {
                Some(Osc7501::Probe) => {
                    self.parser.advance(&mut self.term, &bytes[fed..=i]);
                    fed = i + 1;
                    self.collector
                        .with(|p| p.reply.extend_from_slice(status::PROBE_REPLY));
                }
                Some(Osc7501::Report(r)) => status.push(r),
                None => {}
            }
        }
        self.parser.advance(&mut self.term, &bytes[fed..]);
        let mut out: Output = self.collector.with(std::mem::take).into();
        out.notify = notify;
        out.status = status;
        out
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.clamp(2, MAX_SIZE);
        let rows = rows.clamp(1, MAX_SIZE);
        if (cols, rows) == (self.cols, self.rows) {
            return;
        }
        self.cols = cols;
        self.rows = rows;
        *self
            .collector
            .size
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = (cols, rows);
        self.term.resize(Size { cols, rows });
    }

    #[must_use]
    pub fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    /// True between complete escape sequences and characters: a safe cut point for keyframes.
    #[must_use]
    pub fn at_ground(&self) -> bool {
        self.ground == ParseState::Ground
    }

    #[must_use]
    pub fn term(&self) -> &Term<Collector> {
        &self.term
    }

    #[must_use]
    pub fn mode(&self) -> TermMode {
        *self.term.mode()
    }

    pub fn scroll(&mut self, scroll: Scroll) {
        self.term.scroll_display(scroll);
    }

    #[must_use]
    pub fn display_offset(&self) -> usize {
        self.term.grid().display_offset()
    }

    /// The grid point under a cell of the pane as currently shown (scrollback view included).
    fn view_point(&self, col: u16, row: u16) -> Point {
        let offset = i32::try_from(self.display_offset()).unwrap_or(0);
        let last_col = self.term.grid().columns().saturating_sub(1);
        Point::new(
            Line(i32::from(row) - offset),
            Column(usize::from(col).min(last_col)),
        )
    }

    /// Starts a mouse selection at a cell of the visible pane; `block` selects a rectangle.
    pub fn select_start(&mut self, col: u16, row: u16, block: bool) {
        let ty = if block {
            SelectionType::Block
        } else {
            SelectionType::Simple
        };
        let p = self.view_point(col, row);
        self.term.selection = Some(Selection::new(ty, p, Side::Left));
    }

    pub fn select_update(&mut self, col: u16, row: u16) {
        let p = self.view_point(col, row);
        if let Some(sel) = self.term.selection.as_mut() {
            sel.update(p, Side::Right);
        }
    }

    /// Selected text, `None` when nothing (or only an empty span) is selected.
    #[must_use]
    pub fn selection_text(&self) -> Option<String> {
        self.term
            .selection
            .as_ref()
            .filter(|s| !s.is_empty())
            .and_then(|_| self.term.selection_to_string())
            .filter(|t| !t.is_empty())
    }

    /// Clears the selection; true if there was one (so the pane needs a repaint).
    pub fn clear_selection(&mut self) -> bool {
        self.term.selection.take().is_some()
    }

    #[must_use]
    pub fn selection_range(&self) -> Option<SelectionRange> {
        self.term
            .selection
            .as_ref()
            .and_then(|s| s.to_range(&self.term))
    }

    fn row_text(&self, line: Line) -> (String, bool) {
        let grid = self.term.grid();
        let row = &grid[line];
        let mut s = String::new();
        let cols = grid.columns();
        for x in 0..cols {
            let c = &row[Column(x)];
            if c.flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            s.push(if c.c == '\0' { ' ' } else { c.c });
            if let Some(zw) = c.zerowidth() {
                s.extend(zw.iter());
            }
        }
        let wrapped = row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        (s.trim_end().to_string(), wrapped)
    }

    /// The live screen (ignoring any scrollback view) as trimmed lines plus the cursor.
    #[must_use]
    pub fn probe(&self) -> Probe {
        let rows = self.term.grid().screen_lines();
        let lines = (0..rows)
            .map(|y| self.row_text(Line(i32::try_from(y).unwrap_or(i32::MAX))).0)
            .collect();
        let c = self.term.grid().cursor.point;
        Probe {
            lines,
            cursor: Cursor {
                row: u16::try_from(c.line.0.max(0)).unwrap_or(u16::MAX),
                col: u16::try_from(c.column.0).unwrap_or(u16::MAX),
            },
            cols: self.cols,
            rows: self.rows,
        }
    }

    /// The last `last_n` logical lines of scrollback + screen; soft-wrapped rows are joined.
    #[must_use]
    pub fn text(&self, last_n: usize) -> String {
        let grid = self.term.grid();
        let top = -i32::try_from(grid.history_size()).unwrap_or(0);
        let bottom = i32::try_from(grid.screen_lines()).unwrap_or(0);
        let mut logical: Vec<String> = Vec::new();
        let mut joining = false;
        for y in top..bottom {
            let (s, wrapped) = self.row_text(Line(y));
            if joining {
                if let Some(last) = logical.last_mut() {
                    last.push_str(&s);
                }
            } else {
                logical.push(s);
            }
            joining = wrapped;
        }
        while logical.last().is_some_and(String::is_empty) {
            logical.pop();
        }
        let start = logical.len().saturating_sub(last_n);
        logical[start..].join("\n")
    }

    /// One row with its colours and attributes; whether it goes on in the next one.
    fn row_ansi(&self, y: i32, out: &mut String) -> bool {
        let grid = self.term.grid();
        let cols = grid.columns();
        let row = &grid[Line(y)];
        let wrapped = row[Column(cols - 1)].flags.contains(Flags::WRAPLINE);
        // Trailing default blanks are left out unless the row wraps: the wrap only happens if
        // the full width is written.
        let mut end = cols;
        if !wrapped {
            while end > 0 && is_blank(&row[Column(end - 1)]) {
                end -= 1;
            }
        }
        let mut style: Option<Style> = None;
        let mut x = 0;
        while x < end {
            let c = &row[Column(x)];
            if c.flags.contains(Flags::WIDE_CHAR_SPACER) {
                x += 1;
                continue;
            }
            let s = cell_style(c, &self.term);
            if style != Some(s) {
                sgr(out, s);
                style = Some(s);
            }
            let ch = if c.c == '\0' || c.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER) {
                ' '
            } else {
                c.c
            };
            out.push(ch);
            if let Some(zw) = c.zerowidth() {
                out.extend(zw.iter());
            }
            x += 1;
        }
        wrapped
    }

    /// Bytes that rebuild this screen in a fresh terminal of the same size: scrollback (optional),
    /// visible rows with colours and attributes, then modes and the cursor. What xterm.js's
    /// `SerializeAddon` gave the TS daemon. Limit: alacritty does not expose the inactive buffer, so
    /// while a program is on the alternate screen only that screen is reproduced.
    #[must_use]
    pub fn snapshot_ansi(&self, scrollback: bool) -> String {
        let grid = self.term.grid();
        let mode = *self.term.mode();
        let mut out = String::from("\x1b[0m\x1b[H\x1b[2J\x1b[3J");
        if mode.contains(TermMode::ALT_SCREEN) {
            out.push_str("\x1b[?1049h\x1b[H\x1b[2J");
        }
        let top = if scrollback && !mode.contains(TermMode::ALT_SCREEN) {
            -i32::try_from(grid.history_size()).unwrap_or(0)
        } else {
            0
        };
        let bottom = i32::try_from(grid.screen_lines()).unwrap_or(0);
        for y in top..bottom {
            let wrapped = self.row_ansi(y, &mut out);
            out.push_str("\x1b[0m");
            if y + 1 < bottom && !wrapped {
                out.push_str("\r\n");
            }
        }
        // Modes the program set, so input encoding and mouse reports continue unchanged.
        for (flag, on, off) in [
            (TermMode::APP_CURSOR, "\x1b[?1h", ""),
            (TermMode::APP_KEYPAD, "\x1b=", ""),
            (TermMode::BRACKETED_PASTE, "\x1b[?2004h", ""),
            (TermMode::MOUSE_REPORT_CLICK, "\x1b[?1000h", ""),
            (TermMode::MOUSE_DRAG, "\x1b[?1002h", ""),
            (TermMode::MOUSE_MOTION, "\x1b[?1003h", ""),
            (TermMode::SGR_MOUSE, "\x1b[?1006h", ""),
            (TermMode::FOCUS_IN_OUT, "\x1b[?1004h", ""),
            (TermMode::LINE_WRAP, "", "\x1b[?7l"),
            (TermMode::ORIGIN, "\x1b[?6h", ""),
            (TermMode::INSERT, "\x1b[4h", ""),
        ] {
            out.push_str(if mode.contains(flag) { on } else { off });
        }
        let kitty = kitty_flags(mode);
        if kitty != 0 {
            let _ = write!(out, "\x1b[>{kitty}u");
        }
        let cursor = grid.cursor.point;
        let style = self.term.cursor_style();
        let shape = match (style.shape, style.blinking) {
            (CursorShape::Underline, true) => 3,
            (CursorShape::Underline, false) => 4,
            (CursorShape::Beam, true) => 5,
            (CursorShape::Beam, false) => 6,
            (_, true) => 1,
            (_, false) => 2,
        };
        let _ = write!(
            out,
            "\x1b[{} q\x1b[{};{}H{}",
            shape,
            cursor.line.0.max(0) + 1,
            cursor.column.0 + 1,
            if mode.contains(TermMode::SHOW_CURSOR) {
                "\x1b[?25h"
            } else {
                "\x1b[?25l"
            }
        );
        out
    }
}

fn is_blank(c: &Cell) -> bool {
    (c.c == ' ' || c.c == '\0')
        && c.zerowidth().is_none_or(<[char]>::is_empty)
        && c.bg
            == alacritty_terminal::vte::ansi::Color::Named(
                alacritty_terminal::vte::ansi::NamedColor::Background,
            )
        && !c
            .flags
            .intersects(Flags::INVERSE | Flags::ALL_UNDERLINES | Flags::STRIKEOUT)
}

/// The kitty keyboard flags a program pushed, as the protocol numbers them.
#[must_use]
pub fn kitty_flags(m: TermMode) -> u8 {
    let mut kitty = 0u8;
    for (flag, bit) in [
        (TermMode::DISAMBIGUATE_ESC_CODES, 1),
        (TermMode::REPORT_EVENT_TYPES, 2),
        (TermMode::REPORT_ALTERNATE_KEYS, 4),
        (TermMode::REPORT_ALL_KEYS_AS_ESC, 8),
        (TermMode::REPORT_ASSOCIATED_TEXT, 16),
    ] {
        if m.contains(flag) {
            kitty |= bit;
        }
    }
    kitty
}

/// The sequence to pass to the real terminal for an OSC body, if it is a notification. Only
/// printable text goes out: a control byte in it could make the real terminal run something
/// else (a clipboard write, a screen clear) on the program's behalf.
fn notification(body: &[u8]) -> Option<Vec<u8>> {
    let is_notification =
        body.starts_with(b"9;") || body.starts_with(b"99;") || body.starts_with(b"777;notify;");
    // `char::is_control` is C0, DEL and C1 (U+0080..=U+009F).
    let printable = std::str::from_utf8(body).is_ok_and(|t| !t.chars().any(char::is_control));
    (is_notification && printable).then(|| {
        let mut seq = b"\x1b]".to_vec();
        seq.extend_from_slice(body);
        seq.push(0x07);
        seq
    })
}

impl From<Pending> for Output {
    fn from(p: Pending) -> Output {
        Output {
            reply: p.reply,
            title: p.title,
            bell: p.bell,
            notify: Vec::new(),
            status: Vec::new(),
            clipboard: p.clipboard,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn answers_device_attributes_and_colour_queries() {
        let mut s = Screen::new(80, 24, 100);
        let out = s.write(b"\x1b[c\x1b]11;?\x07");
        let reply = String::from_utf8_lossy(&out.reply);
        assert!(reply.starts_with("\x1b[?"), "{reply:?}");
        assert!(reply.contains("]11;rgb:0000/0000/0000"), "{reply:?}");
    }

    #[test]
    fn sizes_from_clients_are_bounded() {
        let mut s = Screen::new(u16::MAX, u16::MAX, 0);
        assert_eq!(s.size(), (1000, 1000));
        s.resize(80, 24);
        s.resize(u16::MAX, u16::MAX);
        assert_eq!(s.size(), (1000, 1000));
    }

    #[test]
    fn probe_and_text() {
        let mut s = Screen::new(10, 3, 100);
        s.write(b"one\r\ntwo\r\nthree\r\nfour 1234567890");
        let p = s.probe();
        assert_eq!(p.lines, vec!["three", "four 12345", "67890"]);
        assert_eq!(p.cursor, Cursor { row: 2, col: 5 });
        assert_eq!(s.text(2), "three\nfour 1234567890");
        assert_eq!(s.text(10), "one\ntwo\nthree\nfour 1234567890");
    }

    #[test]
    fn ground_tracks_split_sequences() {
        let mut s = Screen::new(10, 3, 0);
        s.write(b"\x1b[3");
        assert!(!s.at_ground());
        s.write(b"1m\x1b]0;ti");
        assert!(!s.at_ground());
        s.write(b"tle\x1b\\");
        assert!(s.at_ground());
        s.write(&"中".as_bytes()[..2]);
        assert!(!s.at_ground());
        s.write(&"中".as_bytes()[2..]);
        assert!(s.at_ground());
    }

    #[test]
    fn mouse_selection_copies_text() {
        let mut s = Screen::new(20, 3, 10);
        s.write(b"hello world\r\nsecond line");
        s.select_start(6, 0, false);
        s.select_update(5, 1);
        assert_eq!(s.selection_text().as_deref(), Some("world\nsecond"));
        assert!(s.selection_range().is_some());
        assert!(s.clear_selection());
        assert_eq!(s.selection_text(), None);
    }

    #[test]
    fn title_and_bell() {
        let mut s = Screen::new(10, 3, 0);
        let out = s.write(b"\x1b]2;hello\x07\x07");
        assert_eq!(out.title, Some(Title::Set("hello".into())));
        assert!(out.bell);
    }

    #[test]
    fn notifications_are_kept_for_the_real_terminal() {
        let mut s = Screen::new(20, 3, 0);
        let out =
            s.write(b"a\x1b]9;Claude needs you\x07b\x1b]0;title\x07\x1b]777;notify;T;B\x1b\\");
        assert_eq!(
            out.notify,
            vec![
                b"\x1b]9;Claude needs you\x07".to_vec(),
                b"\x1b]777;notify;T;B\x07".to_vec()
            ]
        );
        // Split across writes, as pty reads split them.
        assert!(s.write(b"\x1b]99;i=1;he").notify.is_empty());
        assert_eq!(
            s.write(b"llo\x1b\\").notify,
            vec![b"\x1b]99;i=1;hello\x07".to_vec()]
        );
        assert_eq!(s.probe().lines[0], "ab");
    }

    #[test]
    fn notifications_carry_only_printable_text() {
        let mut s = Screen::new(20, 3, 0);
        // An ESC that is not ST ends the OSC: the nested clipboard write must not reach the
        // real terminal inside the notification.
        assert!(
            s.write(b"\x1b]9;hi\x1b]52;c;ZWNobyBwd25lZAo=\x1b[2J\x07")
                .notify
                .is_empty()
        );
        assert!(s.write(b"\x1b]9;a\x1b7b\x07").notify.is_empty());
        assert!(s.write(b"\x1b]9;a\tb\x07").notify.is_empty());
        assert!(
            s.write("\x1b]9;a\u{9b}2Jb\x07".as_bytes())
                .notify
                .is_empty()
        );
        assert!(s.write(b"\x1b]9;a\x7fb\x07").notify.is_empty());
        assert!(s.write(b"\x1b]9;\xff\x07").notify.is_empty());
        assert_eq!(
            s.write(b"\x1b]9;msg\x07").notify,
            vec![b"\x1b]9;msg\x07".to_vec()]
        );
        assert_eq!(
            s.write(b"\x1b]9;msg\x1b\\").notify,
            vec![b"\x1b]9;msg\x07".to_vec()]
        );
        assert_eq!(
            s.write("\x1b]9;任务需要你\x07".as_bytes()).notify,
            vec!["\x1b]9;任务需要你\x07".as_bytes().to_vec()]
        );
        assert!(s.at_ground());
    }

    #[test]
    fn snapshot_rebuilds_the_same_screen() {
        let mut a = Screen::new(12, 4, 100);
        a.write(
            "l1\r\nl2\r\n\x1b[1;31mred\x1b[0m 中文\r\nwrap-me-around-xx\r\n\x1b[?2004h\x1b[>1u\x1b[2;3H"
                .as_bytes(),
        );
        let snap = a.snapshot_ansi(true);
        let mut b = Screen::new(12, 4, 100);
        b.write(snap.as_bytes());
        assert_eq!(a.probe(), b.probe());
        assert_eq!(a.text(100), b.text(100));
        assert_eq!(a.mode(), b.mode());
        let cell = |s: &Screen| s.term().grid()[Line(0)][Column(0)].clone();
        assert_eq!(cell(&a).fg, cell(&b).fg);
        assert!(cell(&b).flags.contains(Flags::BOLD));
    }
}
