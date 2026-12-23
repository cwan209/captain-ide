//! One terminal pane as a GPUI view: feeds the source's bytes to a `Screen`, paints it (`paint.rs`),
//! and turns keys, the input method, the wheel and the mouse into bytes for the program.
//! Structure after herdr-app's `TerminalView` (Apache-2.0): state shared with the canvas through an
//! `Rc<RefCell<_>>`, preedit kept client-side until the input method commits it.

use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;
use std::sync::mpsc::Receiver;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::search::Match;
use captain_client::TermEvent;
use captain_mux::screen::Screen;
use gpui_kit::TestSupportExt as _;
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Bounds, ClipboardItem, ElementInputHandler, EntityInputHandler, FocusHandle, Focusable,
    KeyDownEvent, MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Point,
    ScrollEvent, SharedString, Size, Task, UTF16Selection, Window, canvas, div, point, px, size,
};

use super::keys::{self, Key, KeyPress, Modes, Mods};
use super::mouse::{self, Button, Wheel};
use super::palette::Palette;
use super::perf::Samples;
use super::reconnect;
use super::search::Search;
use super::source::Source;
use crate::ui::menu::MenuExt as _;
use crate::{t, tf};

mod find;
mod links;
mod menu;
mod replayed;
mod select;
mod status;
mod tab_keys;

pub use links::tell_cmd;

/// Parsing budget per turn: a flooding pane yields to typing in the others after this long.
const PARSE_BUDGET: Duration = Duration::from_millis(6);
const SCROLLBACK: usize = 10_000;

/// Opens a pane's source at `cols` × `rows`.
pub type Connect = Box<dyn FnOnce(u16, u16) -> Result<(Source, Receiver<TermEvent>), String>>;

#[derive(Debug, Default)]
pub struct PanePerf {
    /// Prepaint + paint of this pane.
    pub paint: Samples,
    /// Key sent → first frame painted after the program answered.
    pub echo: Samples,
    pub key_at: Option<Instant>,
    pub answered: bool,
    pub bytes: u64,
    /// The size the source was attached at, and the snapshots it sent (count, last one's bytes):
    /// the smoke reads them off `term-diag` when a pane stays black (#583).
    pub attached: Option<(u16, u16)>,
    pub snapshots: (u32, usize),
}

/// What the canvas reads and writes each frame.
pub struct Shared {
    pub screen: Screen,
    pub palette: Palette,
    pub source: Option<Source>,
    /// Connects the source once the first layout knows the pane's size: attaching at a guessed
    /// size replays the snapshot at that size, and the reflow to the real one leaves stale rows.
    pub connect: Option<Connect>,
    events: async_channel::Sender<TermEvent>,
    /// Input-method composition, drawn at the caret, never sent until committed.
    pub marked: Option<String>,
    /// Pane origin and cell size from the last layout, for mouse hits and the candidate window.
    pub origin: Point<Pixels>,
    pub cell: Size<Pixels>,
    pub perf: PanePerf,
    pub status: Option<String>,
    /// The size of an ended full screen: it can't wrap again, so a small pane shrinks its text.
    pub drawn: Option<(u16, u16)>,
    /// The program is the person's own, on the app's pty: nobody else shares its size, so it may be
    /// as narrow as its pane.
    pub own: bool,
    /// Nothing more comes: the status strip stays, so the screen leaves it room.
    ended: bool,
    /// The person has typed into this pane.
    pub typed: bool,
    /// ⌘F state; an empty query highlights nothing.
    pub search: Search,
    /// The link under the pointer while ⌘ is held.
    pub link: Option<Match>,
    /// The program's last OSC 52 text, until the pane hands it to the clipboard.
    clipboard: Option<String>,
    /// The run attached again after the daemon dropped it (`reconnect.rs`).
    swaps: Option<std::sync::mpsc::Receiver<Source>>,
}

impl std::fmt::Debug for Shared {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Shared")
            .field("screen", &self.screen)
            .field("status", &self.status)
            .finish_non_exhaustive()
    }
}

impl Shared {
    /// Called from layout with the pane's real size: connects the source on first use.
    pub fn connect_at(&mut self, cols: u16, rows: u16) {
        let Some(connect) = self.connect.take() else {
            return;
        };
        match connect(cols, rows) {
            Ok((source, rx)) => {
                self.perf.attached = Some((cols, rows));
                let plan = source.plan();
                self.source = Some(source);
                let tx = self.events.clone();
                let (swap, swaps) = std::sync::mpsc::channel();
                self.swaps = Some(swaps);
                let _ = std::thread::Builder::new()
                    .name("pane-events".into())
                    .spawn(move || reconnect::forward(rx, &tx, &swap, plan, (cols, rows)));
            }
            Err(e) => self.status = Some(e),
        }
    }

    pub fn send(&mut self, bytes: &[u8]) {
        if let Some(s) = &self.source {
            s.input(bytes);
        }
    }

    /// Typed input: scrolls back to the live screen and starts the echo clock.
    fn send_typed(&mut self, bytes: &[u8]) {
        self.typed = true;
        if self.screen.display_offset() > 0 {
            self.screen.scroll(Scroll::Bottom);
        }
        let _ = self.screen.clear_selection();
        if self.perf.key_at.is_none() {
            self.perf.key_at = Some(Instant::now());
            self.perf.answered = false;
        }
        self.send(bytes);
    }

    fn modes(&self) -> Modes {
        let m = self.screen.mode();
        Modes {
            kitty: captain_mux::screen::kitty_flags(m),
            app_cursor: m.contains(TermMode::APP_CURSOR),
            // An agent's screen may be full, its input is still a line.
            line: !m.contains(TermMode::ALT_SCREEN)
                || self.source.as_ref().is_some_and(|s| s.run_id().is_some()),
        }
    }

    /// The cell under a window position, clamped to the pane.
    fn cell_at(&self, pos: Point<Pixels>) -> (u16, u16) {
        let (cols, rows) = self.screen.size();
        let width = f32::from(self.cell.width).max(1.0);
        let height = f32::from(self.cell.height).max(1.0);
        let col = (f32::from(pos.x - self.origin.x) / width).floor().max(0.0);
        let row = (f32::from(pos.y - self.origin.y) / height).floor().max(0.0);
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let (col, row) = (col as u16, row as u16);
        (
            col.min(cols.saturating_sub(1)),
            row.min(rows.saturating_sub(1)),
        )
    }
}

#[derive(Debug)]
pub struct TermPane {
    pub shared: Rc<RefCell<Shared>>,
    pub label: String,
    focus: FocusHandle,
    wheel_px: f32,
    selecting: Option<select::Drag>,
    /// The left button went down on a link: its drag and release are not the program's either.
    on_link: bool,
    roots: Option<links::Roots>,
    /// How opening a clicked path went.
    notice: Option<SharedString>,
    /// Focus at the last render: losing it hands an agent's run back (`holder.rs`).
    was_focused: bool,
    find: Option<find::FindBar>,
    _pump: Task<()>,
}

impl TermPane {
    pub fn new(label: String, connect: Connect, cx: &mut Context<Self>) -> Self {
        tab_keys::ensure(cx);
        let (events, rx) = async_channel::unbounded::<TermEvent>();
        let shared = Rc::new(RefCell::new(Shared {
            screen: Screen::new(80, 24, SCROLLBACK),
            palette: Palette::default(),
            source: None,
            connect: Some(connect),
            events,
            marked: None,
            origin: Point::default(),
            cell: size(px(8.), px(16.)),
            perf: PanePerf::default(),
            status: None,
            drawn: None,
            own: false,
            ended: false,
            typed: false,
            search: Search::default(),
            link: None,
            clipboard: None,
            swaps: None,
        }));
        let pump = Self::pump(rx, cx);
        Self {
            shared,
            label,
            focus: cx.focus_handle(),
            wheel_px: 0.0,
            selecting: None,
            on_link: false,
            roots: None,
            notice: None,
            was_focused: false,
            find: None,
            _pump: pump,
        }
    }

    /// Moves events from the reader thread onto the UI thread, parsing at most `PARSE_BUDGET` per
    /// turn so six flooding panes still leave the keyboard responsive.
    fn pump(arx: async_channel::Receiver<TermEvent>, cx: &mut Context<Self>) -> Task<()> {
        cx.spawn(async move |this, cx| {
            while let Ok(first) = arx.recv().await {
                let more = this.update(cx, |pane, cx| {
                    let started = Instant::now();
                    let mut sh = pane.shared.borrow_mut();
                    // A new source arrives before its first snapshot, on the same thread.
                    if let Some(source) = sh.swaps.as_ref().and_then(|s| s.try_recv().ok()) {
                        // A resumed run has a new id: the header and the input box follow it.
                        pane.label = source.label();
                        sh.source = Some(source);
                    }
                    let mut parsed = sh.apply(first);
                    while started.elapsed() < PARSE_BUDGET {
                        match arx.try_recv() {
                            Ok(ev) => parsed += sh.apply(ev),
                            Err(_) => break,
                        }
                    }
                    if let Some(source) = &sh.source {
                        source.grant(parsed);
                    }
                    drop(sh);
                    pane.flush_clipboard(cx);
                    cx.notify();
                    !arx.is_empty()
                });
                match more {
                    Ok(true) => {
                        cx.background_executor()
                            .timer(Duration::from_millis(1))
                            .await;
                    }
                    Ok(false) => {}
                    Err(_) => return,
                }
            }
        })
    }

    /// Output from the owner rather than the source (`Source::fed`): a replay, or a test.
    pub fn feed(&mut self, ev: TermEvent, cx: &mut Context<Self>) {
        self.shared.borrow_mut().apply(ev);
        self.flush_clipboard(cx);
        cx.notify();
    }

    /// Connecting failed. A run's pane keeps trying for a while; [`Self::connect_again`] tries at
    /// once, and what the earlier attempt still finds then goes nowhere.
    #[must_use]
    pub fn missed(&self) -> bool {
        let sh = self.shared.borrow();
        match &sh.source {
            Some(source) => matches!(source, Source::Waiting(_)),
            None => sh.connect.is_none(),
        }
    }

    /// Quitting the app now would end a program in it.
    #[must_use]
    pub fn runs_something(&self) -> bool {
        let sh = self.shared.borrow();
        !sh.ended && sh.source.as_ref().is_some_and(Source::runs_something)
    }

    /// Its program is gone; the last screen stays.
    #[must_use]
    pub fn ended(&self) -> bool {
        self.shared.borrow().ended
    }

    /// Connects at the next layout, in place of a try that failed: the pane keeps its focus and
    /// its splits.
    pub fn connect_again(&mut self, connect: Connect, cx: &mut Context<Self>) {
        let mut sh = self.shared.borrow_mut();
        sh.connect = Some(connect);
        sh.status = None;
        drop(sh);
        cx.notify();
    }

    #[must_use]
    pub fn focus_handle(&self) -> &FocusHandle {
        &self.focus
    }

    fn key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        // Keys typed in the find bar bubble through here: they are the bar's.
        if !self.focus.is_focused(window) {
            return;
        }
        let k = &ev.keystroke;
        if k.modifiers.platform {
            match k.key.as_str() {
                "c" => self.copy(cx),
                "v" => self.paste(cx),
                "f" => self.open_find(window, cx),
                _ => return self.press(ev, cx),
            }
            cx.stop_propagation();
            return;
        }
        self.press(ev, cx);
    }

    /// Hands a key to the program; one it has no bytes for goes on to the app.
    fn press(&mut self, ev: &KeyDownEvent, cx: &mut Context<Self>) {
        let Some(press) = to_press(ev) else {
            return;
        };
        let mut sh = self.shared.borrow_mut();
        if let Some(bytes) = keys::encode(&press, sh.modes()) {
            sh.send_typed(&bytes);
            drop(sh);
            if !shows_ime_the_key(&press) {
                cx.stop_propagation();
            }
            cx.notify();
        }
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = self.shared.borrow().screen.selection_text() {
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        let Some(text) = cx.read_from_clipboard().and_then(|c| c.text()) else {
            return;
        };
        let mut sh = self.shared.borrow_mut();
        let bracketed = sh.screen.mode().contains(TermMode::BRACKETED_PASTE);
        sh.send_typed(&keys::paste(&text, bracketed));
        drop(sh);
        cx.notify();
    }

    fn scroll(&mut self, ev: &ScrollEvent, _w: &mut Window, cx: &mut Context<Self>) {
        let mut sh = self.shared.borrow_mut();
        let line_h = sh.cell.height;
        self.wheel_px += f32::from(ev.delta.pixel_delta(line_h).y);
        let h = f32::from(line_h).max(1.0);
        #[allow(clippy::cast_possible_truncation)]
        let lines = (self.wheel_px / h).trunc() as i32;
        if lines == 0 {
            return;
        }
        #[allow(clippy::cast_precision_loss)]
        {
            self.wheel_px -= lines as f32 * h;
        }
        let (col, row) = sh.cell_at(ev.position);
        match mouse::wheel(sh.screen.mode(), lines, col, row) {
            Wheel::Send(bytes) => sh.send(&bytes),
            Wheel::Scroll(n) => sh.screen.scroll(Scroll::Delta(n)),
        }
        drop(sh);
        cx.stop_propagation();
        cx.notify();
    }

    fn mouse_down(&mut self, ev: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus, cx);
        self.on_link = false;
        if ev.modifiers.platform && self.click_link(ev.position, cx) {
            self.on_link = true;
            return;
        }
        let mut sh = self.shared.borrow_mut();
        let (col, row) = sh.cell_at(ev.position);
        let mode = sh.screen.mode();
        // Shift forces our own selection even when the program wants the mouse, as in iTerm.
        if mouse::reporting(mode) && !ev.modifiers.shift {
            if let Some(b) = mouse::report(mode, Button::Left, col, row, true, false) {
                sh.send(&b);
            }
        } else {
            match ev.click_count {
                2 => sh.screen.select_whole(col, row, false),
                3.. => sh.screen.select_whole(col, row, true),
                _ => sh.screen.select_start(col, row, ev.modifiers.alt),
            }
            self.selecting = Some(select::Drag::default());
        }
        drop(sh);
        cx.notify();
    }

    fn mouse_move(&mut self, ev: &MouseMoveEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if self.hover_link(ev.position, ev.modifiers) {
            cx.notify();
        }
        // A selection follows the pointer out of the pane too: `select.rs`.
        if ev.pressed_button != Some(MouseButton::Left) || self.on_link || self.selecting.is_some()
        {
            return;
        }
        let mut sh = self.shared.borrow_mut();
        let (col, row) = sh.cell_at(ev.position);
        if sh.screen.mode().contains(TermMode::MOUSE_DRAG)
            && let Some(b) = mouse::report(sh.screen.mode(), Button::Left, col, row, true, true)
        {
            sh.send(&b);
        }
        drop(sh);
        cx.notify();
    }

    fn mouse_up(&mut self, ev: &MouseUpEvent, _w: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.on_link) {
            return;
        }
        if self.selecting.take().is_some() {
            cx.notify();
            return;
        }
        let mut sh = self.shared.borrow_mut();
        if mouse::reporting(sh.screen.mode()) {
            let (col, row) = sh.cell_at(ev.position);
            if let Some(b) = mouse::report(sh.screen.mode(), Button::Left, col, row, false, false) {
                sh.send(&b);
            }
        }
        drop(sh);
        cx.notify();
    }
}

impl Shared {
    /// Applies one event; returns the output bytes it parsed, which the pane grants back.
    fn apply(&mut self, ev: TermEvent) -> usize {
        match ev {
            TermEvent::Snapshot { data, cols, rows } => {
                // A fresh screen at the daemon's size; the next layout resizes it to ours.
                self.screen = Screen::new(cols, rows, SCROLLBACK);
                self.status = None;
                self.drawn = None;
                self.ended = false;
                self.perf.snapshots = (self.perf.snapshots.0 + 1, data.len());
                let _ = self.screen.write(&data);
                return data.len();
            }
            TermEvent::Output(bytes) => {
                self.perf.bytes += bytes.len() as u64;
                let out = self.screen.write(&bytes);
                // A run's questions are answered by the daemon's own screen; ours would answer
                // twice. A shell of the app's has only this one: vim took the dark background for
                // a light one, and programs that wait for an answer waited (12/23).
                if !out.reply.is_empty()
                    && self.source.as_ref().is_some_and(|s| s.run_id().is_none())
                {
                    self.send(&out.reply);
                }
                if out.clipboard.is_some() {
                    self.clipboard = out.clipboard;
                }
                if self.perf.key_at.is_some() {
                    self.perf.answered = true;
                }
                return bytes.len();
            }
            TermEvent::Ended { state, exit_code } => {
                self.status = Some(ended_text(&state, exit_code));
                let full = self.screen.mode().contains(TermMode::ALT_SCREEN);
                self.drawn = full.then(|| self.screen.size());
                self.ended = true;
            }
            TermEvent::Error(e) => self.status = Some(e),
        }
        0
    }
}

/// GPUI's keystroke as our platform-free key press. Option is Alt (Meta), as Claude Code expects
/// for its Alt shortcuts; typing accented letters with Option goes through the input box.
/// Shift + Enter is left unhandled after we send it, so GPUI also hands the event to the input
/// method: an IME that toggles Chinese/English on a lone Shift tap (Sogou) otherwise sees only
/// Shift go down and up and flips to English after every Shift+Enter newline. With nothing
/// composing the IME answers with a command selector GPUI drops, so the key is not sent twice.
/// Shift+Tab stays ours: going on, it would reach the window's focus-previous binding.
fn shows_ime_the_key(press: &KeyPress) -> bool {
    let m = press.mods;
    m.shift && !m.ctrl && !m.alt && !m.cmd && press.key == Key::Enter
}

fn to_press(ev: &KeyDownEvent) -> Option<KeyPress> {
    let k = &ev.keystroke;
    let m = k.modifiers;
    let key = match k.key.as_str() {
        "enter" => Key::Enter,
        "tab" => Key::Tab,
        "backspace" => Key::Backspace,
        "escape" => Key::Escape,
        "space" => Key::Space,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "insert" => Key::Insert,
        "delete" => Key::Delete,
        name => {
            if let Some(n) = name.strip_prefix('f').and_then(|n| n.parse::<u8>().ok())
                && (1..=12).contains(&n)
            {
                Key::F(n)
            } else {
                let mut it = name.chars();
                match (it.next(), it.next()) {
                    (Some(c), None) => Key::Char(c.to_ascii_lowercase()),
                    _ => return None,
                }
            }
        }
    };
    let text = match key {
        Key::Space => Some(" ".to_owned()),
        Key::Char(c) if m.alt => Some(if m.shift {
            c.to_ascii_uppercase().to_string()
        } else {
            c.to_string()
        }),
        Key::Char(_) => k.key_char.clone(),
        _ => None,
    };
    Some(KeyPress {
        key,
        mods: Mods {
            shift: m.shift,
            alt: m.alt,
            ctrl: m.control,
            cmd: m.platform,
        },
        text,
        repeat: ev.is_held,
    })
}

impl Focusable for TermPane {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Render for TermPane {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let shared = Rc::clone(&self.shared);
        let focus = self.focus.clone();
        let focused = focus.is_focused(window);
        if self.was_focused
            && !focused
            && let Some(source) = &self.shared.borrow().source
        {
            source.release();
        }
        self.was_focused = focused;
        let this = cx.entity();
        let find = self.render_find(cx);
        let status = self.render_status(cx);
        let diag = self.render_diag();
        self.sync_link(window);
        let pointer = self.shared.borrow().link.is_some();
        let ended = self.shared.borrow().ended;
        let (menu, pick) = (self.menu(), Self::menu_pick(cx));
        div()
            .id("term-pane")
            .test_support()
            .aria_label(self.label.clone())
            .relative()
            .size_full()
            .when(ended, |d| d.pb(status::STRIP_H))
            .when(pointer, Styled::cursor_pointer)
            .key_context(tab_keys::CONTEXT)
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::key_down))
            .on_scroll(cx.listener(Self::scroll))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::mouse_up))
            .child(
                div().id("term-screen").test_support().size_full().child(
                    canvas(
                        move |bounds, window, cx| {
                            super::paint::prepaint(&shared, bounds, focused, window, cx)
                        },
                        move |bounds, prepared, window, cx| {
                            // An ended screen keeps the columns it was drawn at: ones past the edge
                            // covered the panel beside it (Mac mini 12/22).
                            let mask = gpui_kit::ContentMask { bounds };
                            window.with_content_mask(Some(mask), |window| {
                                super::paint::paint(&prepared, bounds, window, cx);
                            });
                            select::follow(&this, window, cx);
                            window.handle_input(&focus, ElementInputHandler::new(bounds, this), cx);
                        },
                    )
                    .size_full(),
                ),
            )
            .children(status)
            .child(diag)
            .children(find)
            .captain_menu(menu, pick)
    }
}

impl EntityInputHandler for TermPane {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        adjusted: &mut Option<Range<usize>>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let marked = self.shared.borrow().marked.clone().unwrap_or_default();
        let units: Vec<u16> = marked.encode_utf16().collect();
        let range = range.start.min(units.len())..range.end.min(units.len());
        *adjusted = Some(range.clone());
        Some(String::from_utf16_lossy(&units[range]))
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled: bool,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        let len = self
            .shared
            .borrow()
            .marked
            .as_ref()
            .map_or(0, |m| m.encode_utf16().count());
        Some(UTF16Selection {
            range: len..len,
            reversed: false,
        })
    }

    fn marked_text_range(&self, _w: &mut Window, _cx: &mut Context<Self>) -> Option<Range<usize>> {
        self.shared
            .borrow()
            .marked
            .as_ref()
            .filter(|m| !m.is_empty())
            .map(|m| 0..m.encode_utf16().count())
    }

    fn unmark_text(&mut self, _w: &mut Window, cx: &mut Context<Self>) {
        self.shared.borrow_mut().marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut sh = self.shared.borrow_mut();
        sh.marked = None;
        // A lone control character is the echo of a key `key_down` already sent and showed the
        // input method (`shows_ime_the_key`); sending it again would press Enter twice.
        if !text.is_empty() && !text.chars().all(char::is_control) {
            // Committed input-method text (pinyin → 中文) and plain typing that went through the
            // input method: the program sees it as typed characters.
            sh.send_typed(&keys::paste(text, false));
        }
        drop(sh);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        _range: Option<Range<usize>>,
        text: &str,
        _selected: Option<Range<usize>>,
        _w: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.shared.borrow_mut().marked = (!text.is_empty()).then(|| text.to_owned());
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        _element: Bounds<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let sh = self.shared.borrow();
        let (col, row) = sh
            .screen
            .term()
            .grid()
            .cursor
            .point
            .column
            .0
            .try_into()
            .ok()
            .zip(u16::try_from(sh.screen.term().grid().cursor.point.line.0.max(0)).ok())?;
        let col: u16 = col;
        let before = sh.marked.as_deref().map_or(0, |m| {
            let units: Vec<u16> = m.encode_utf16().collect();
            let head = String::from_utf16_lossy(&units[..range.start.min(units.len())]);
            unicode_width::UnicodeWidthStr::width(head.as_str())
        });
        let before = u16::try_from(before).unwrap_or(u16::MAX);
        let x = sh.origin.x + sh.cell.width * (f32::from(col) + f32::from(before));
        let y = sh.origin.y + sh.cell.height * f32::from(row);
        Some(Bounds::new(point(x, y), sh.cell))
    }

    fn character_index_for_point(
        &mut self,
        _point: Point<Pixels>,
        _w: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        None
    }
}

/// The status line for a run whose process is gone: how it ended, then its exit code if it has one.
#[must_use]
pub fn ended_text(state: &str, exit_code: Option<i64>) -> String {
    let how = match state {
        "exited" => t!("已结束", "Ended").to_owned(),
        "killed" => t!("已结束 · 被停止", "Ended · stopped").to_owned(),
        "interrupted" => t!("已结束 · 被中断", "Ended · interrupted").to_owned(),
        other => tf!("已结束（{other}）", "Ended ({other})"),
    };
    // A stopped run's code is whatever the agent returned on the way out (often 0): not news.
    match exit_code {
        Some(c) if state != "killed" => tf!("{how} · 退出码 {c}", "{how} · exit code {c}"),
        _ => how,
    }
}

#[cfg(test)]
mod ended_tests {
    use super::ended_text;

    #[test]
    fn a_stopped_run_shows_no_exit_code() {
        assert_eq!(ended_text("killed", Some(0)), "已结束 · 被停止");
        assert_eq!(ended_text("exited", Some(1)), "已结束 · 退出码 1");
    }
}
