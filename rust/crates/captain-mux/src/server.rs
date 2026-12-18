//! The mux server: owns every pty, its emulator and the layout, and composes the screen.
//! Same split as tmux and herdr; clients only relay bytes.
//!
//! One thread runs all state; pty readers and client readers feed it through a bounded channel,
//! so a flooding program is slowed by backpressure instead of growing memory.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::Rgb;
use anyhow::{Context, Result};

use crate::input::{PrefixKey, Token, Tokenizer, prefix_key};
use crate::layout::{Border, Node, PaneId, Rect, Split, neighbor};
use crate::pane::{OuterColors, Pane, PaneEvent, Spawn};
use crate::proto::{self, Hello, Resize};
use crate::render::{Col, Frame, Style, draw_borders, draw_pane};

pub type ClientId = u32;

#[derive(Debug)]
pub enum Ev {
    Pane(PaneEvent),
    ClientNew(ClientId, UnixStream),
    ClientFrame(ClientId, u8, Vec<u8>),
    ClientGone(ClientId),
}

/// Keeps the frame rate near 120 Hz under floods while a single keystroke still renders at once.
const FRAME_INTERVAL: Duration = Duration::from_millis(8);

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct OuterModes {
    kitty: u8,
    app_cursor: bool,
    app_keypad: bool,
    mouse_motion: bool,
}

struct Client {
    stream: UnixStream,
    tok: Tokenizer,
    prefix: bool,
    paste: bool,
    size: Option<(u16, u16)>,
    prev: Option<Frame>,
    modes: Option<OuterModes>,
    /// Bytes for the pane that typed during a paste, kept so the paste reaches one pane only.
    paste_target: Option<PaneId>,
}

#[allow(missing_debug_implementations)] // owns panes, which have no useful Debug
pub struct Server {
    panes: BTreeMap<PaneId, Pane>,
    layout: Option<Node>,
    rects: Vec<(PaneId, Rect)>,
    focus: PaneId,
    zoom: bool,
    next_pane: PaneId,
    clients: BTreeMap<ClientId, Client>,
    size: (u16, u16),
    colors: OuterColors,
    first_spawn: Spawn,
    local_tx: Sender<PaneEvent>,
    local_rx: Receiver<PaneEvent>,
    tx: SyncSender<Ev>,
    drag: Option<Border>,
    mouse_down: Option<PaneId>,
    dirty: bool,
    last_render: Instant,
    bell: Option<(PaneId, Instant)>,
}

#[must_use]
#[allow(unsafe_code)]
pub fn default_socket() -> PathBuf {
    if let Some(p) = std::env::var_os("CAPTAIN_MUX_SOCKET") {
        return PathBuf::from(p);
    }
    // SAFETY: getuid has no preconditions and cannot fail.
    let uid = unsafe { libc::getuid() };
    std::env::temp_dir()
        .join(format!("capi-mux-{uid}"))
        .join("default")
}

pub fn run(socket: &Path) -> Result<()> {
    if let Some(dir) = socket.parent() {
        std::fs::create_dir_all(dir).context("socket dir")?;
        // Anyone who can open the socket can type into every pane.
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    if socket.exists() {
        // Only a socket nobody answers on is stale. A live server that refuses one connect
        // (seen once on macOS CI) must not lose its socket to us: that orphans every pane.
        if connect(socket).is_ok() {
            anyhow::bail!("a server is already listening on {}", socket.display());
        }
        std::fs::remove_file(socket)?;
    }
    let listener = UnixListener::bind(socket).context("bind")?;
    let (tx, rx) = mpsc::sync_channel::<Ev>(256);
    let accept_tx = tx.clone();
    thread::Builder::new()
        .name("accept".into())
        .spawn(move || {
            let mut next: ClientId = 1;
            for stream in listener.incoming() {
                let Ok(stream) = stream else { continue };
                let id = next;
                next += 1;
                let Ok(mut reader) = stream.try_clone() else {
                    continue;
                };
                if accept_tx.send(Ev::ClientNew(id, stream)).is_err() {
                    return;
                }
                let tx = accept_tx.clone();
                let _ = thread::Builder::new()
                    .name(format!("client-{id}"))
                    .spawn(move || {
                        while let Ok((kind, payload)) = proto::read_frame(&mut reader) {
                            if tx.send(Ev::ClientFrame(id, kind, payload)).is_err() {
                                return;
                            }
                        }
                        let _ = tx.send(Ev::ClientGone(id));
                    });
            }
        })?;

    let (local_tx, local_rx) = mpsc::channel();
    let mut server = Server {
        panes: BTreeMap::new(),
        layout: None,
        rects: Vec::new(),
        focus: 0,
        zoom: false,
        next_pane: 1,
        clients: BTreeMap::new(),
        size: (80, 24),
        colors: OuterColors::default(),
        first_spawn: Spawn {
            argv: Vec::new(),
            cwd: None,
        },
        local_tx,
        local_rx,
        tx,
        drag: None,
        mouse_down: None,
        dirty: false,
        last_render: Instant::now(),
        bell: None,
    };
    let result = server.main_loop(&rx);
    let _ = std::fs::remove_file(socket);
    result
}

impl Server {
    fn main_loop(&mut self, rx: &Receiver<Ev>) -> Result<()> {
        // The first client must arrive; a server with no panes and no clients has nothing to do.
        let mut started = false;
        loop {
            let wait = if self.dirty {
                FRAME_INTERVAL.saturating_sub(self.last_render.elapsed())
            } else {
                Duration::from_hours(1)
            };
            match rx.recv_timeout(wait) {
                Ok(ev) => {
                    self.handle(ev);
                    // Drain whatever else is queued so a flood is parsed before we paint once.
                    let deadline = Instant::now() + FRAME_INTERVAL;
                    while Instant::now() < deadline {
                        match rx.try_recv() {
                            Ok(ev) => self.handle(ev),
                            Err(_) => break,
                        }
                    }
                }
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return Ok(()),
            }
            self.drain_local();
            if !self.panes.is_empty() {
                started = true;
            }
            if started && self.panes.is_empty() {
                for c in self.clients.values_mut() {
                    let _ = proto::write_frame(&mut c.stream, proto::EXIT, b"all panes closed");
                }
                return Ok(());
            }
            if self.dirty && self.last_render.elapsed() >= FRAME_INTERVAL {
                self.render();
            }
        }
    }

    fn drain_local(&mut self) {
        while let Ok(ev) = self.local_rx.try_recv() {
            self.handle_pane(ev);
        }
    }

    fn handle(&mut self, ev: Ev) {
        match ev {
            Ev::Pane(p) => self.handle_pane(p),
            Ev::ClientNew(id, stream) => {
                self.clients.insert(
                    id,
                    Client {
                        stream,
                        tok: Tokenizer::default(),
                        prefix: false,
                        paste: false,
                        size: None,
                        prev: None,
                        modes: None,
                        paste_target: None,
                    },
                );
            }
            Ev::ClientGone(id) => {
                self.clients.remove(&id);
                self.fit_size();
            }
            Ev::ClientFrame(id, kind, payload) => self.client_frame(id, kind, &payload),
        }
    }

    fn handle_pane(&mut self, ev: PaneEvent) {
        match ev {
            PaneEvent::Output(id, bytes) => {
                if let Some(p) = self.panes.get_mut(&id) {
                    p.feed(&bytes);
                    self.dirty = true;
                }
            }
            PaneEvent::Reply(id, bytes) => {
                if let Some(p) = self.panes.get_mut(&id) {
                    p.write(&bytes);
                }
            }
            PaneEvent::Title(id, t) => {
                if let Some(p) = self.panes.get_mut(&id) {
                    if let Some(t) = t {
                        p.title = t;
                    }
                    self.dirty = true;
                }
            }
            PaneEvent::Bell(id) => {
                self.bell = Some((id, Instant::now()));
                self.dirty = true;
            }
            PaneEvent::Exited(id) => self.close_pane(id),
        }
    }

    fn client_frame(&mut self, id: ClientId, kind: u8, payload: &[u8]) {
        match kind {
            proto::HELLO => {
                let Ok(hello) = serde_json::from_slice::<Hello>(payload) else {
                    return;
                };
                if let Some((r, g, b)) = hello.fg {
                    self.colors.fg = Rgb { r, g, b };
                }
                if let Some((r, g, b)) = hello.bg {
                    self.colors.bg = Rgb { r, g, b };
                }
                if let Some(c) = self.clients.get_mut(&id) {
                    c.size = Some((hello.cols, hello.rows));
                }
                if self.panes.is_empty() {
                    self.first_spawn = Spawn {
                        argv: hello.argv,
                        cwd: hello.cwd.map(PathBuf::from),
                    };
                }
                self.fit_size();
                if self.panes.is_empty() {
                    let spawn = Spawn {
                        argv: self.first_spawn.argv.clone(),
                        cwd: self.first_spawn.cwd.clone(),
                    };
                    if let Err(e) = self.spawn_pane(None, Split::Horizontal, &spawn) {
                        log(&format!("first pane: {e:#}"));
                        if let Some(c) = self.clients.get_mut(&id) {
                            let _ = proto::write_frame(
                                &mut c.stream,
                                proto::EXIT,
                                format!("could not start: {e:#}").as_bytes(),
                            );
                        }
                    }
                }
                self.dirty = true;
            }
            proto::RESIZE => {
                let Ok(r) = serde_json::from_slice::<Resize>(payload) else {
                    return;
                };
                if let Some(c) = self.clients.get_mut(&id) {
                    c.size = Some((r.cols, r.rows));
                    c.prev = None;
                }
                self.fit_size();
            }
            proto::INPUT => self.client_input(id, payload),
            _ => {}
        }
    }

    /// Panes are sized for the smallest attached client, as tmux does by default.
    fn fit_size(&mut self) {
        let size = self.clients.values().filter_map(|c| c.size).fold(
            None,
            |acc: Option<(u16, u16)>, (w, h)| match acc {
                None => Some((w, h)),
                Some((aw, ah)) => Some((aw.min(w), ah.min(h))),
            },
        );
        if let Some(size) = size
            && size != self.size
        {
            self.size = size;
            for c in self.clients.values_mut() {
                c.prev = None;
            }
        }
        self.relayout();
    }

    fn area(&self) -> Rect {
        Rect {
            x: 0,
            y: 0,
            w: self.size.0.max(4),
            // The last row is the status bar.
            h: self.size.1.saturating_sub(1).max(2),
        }
    }

    fn relayout(&mut self) {
        let area = self.area();
        let mut rects = Vec::new();
        if let Some(l) = &self.layout {
            l.panes(area, &mut rects);
        }
        if self.zoom {
            rects = vec![(self.focus, area)];
        }
        for (id, r) in &rects {
            if let Some(p) = self.panes.get_mut(id) {
                p.resize(r.w, r.h);
            }
        }
        self.rects = rects;
        self.dirty = true;
    }

    fn spawn_pane(&mut self, target: Option<PaneId>, dir: Split, spawn: &Spawn) -> Result<()> {
        let id = self.next_pane;
        self.next_pane += 1;
        // Start at the size the pane will get so the program's first paint is already right.
        let mut probe = self.layout.clone().unwrap_or(Node::Leaf(id));
        if let Some(t) = target {
            probe.split(t, dir, id);
        }
        let mut rects = Vec::new();
        probe.panes(self.area(), &mut rects);
        let (cols, rows) = rects
            .iter()
            .find(|(p, _)| *p == id)
            .map_or((80, 24), |(_, r)| (r.w, r.h));
        let pane = Pane::spawn(
            id,
            spawn,
            cols,
            rows,
            self.colors,
            self.local_tx.clone(),
            self.tx.clone(),
        )?;
        self.panes.insert(id, pane);
        self.layout = Some(probe);
        self.focus = id;
        self.zoom = false;
        self.relayout();
        Ok(())
    }

    fn close_pane(&mut self, id: PaneId) {
        if let Some(mut p) = self.panes.remove(&id) {
            p.kill();
        }
        let neighbor_focus = self.rects.iter().map(|(p, _)| *p).rfind(|p| *p != id);
        match &mut self.layout {
            Some(Node::Leaf(p)) if *p == id => self.layout = None,
            Some(l) => {
                l.remove(id);
            }
            None => {}
        }
        if self.focus == id {
            self.focus = neighbor_focus.unwrap_or(0);
            self.zoom = false;
        }
        if self.mouse_down == Some(id) {
            self.mouse_down = None;
        }
        self.drag = None;
        self.relayout();
    }

    fn focused(&mut self) -> Option<&mut Pane> {
        self.panes.get_mut(&self.focus)
    }

    fn client_input(&mut self, cid: ClientId, data: &[u8]) {
        let Some(c) = self.clients.get_mut(&cid) else {
            return;
        };
        let tokens = c.tok.feed(data);
        for t in tokens {
            self.token(cid, t);
        }
    }

    fn token(&mut self, cid: ClientId, t: Token) {
        let (prefix, paste) = match self.clients.get(&cid) {
            Some(c) => (c.prefix, c.paste),
            None => return,
        };
        match t {
            Token::Prefix if paste => self.send_focused(b"\x02"),
            Token::Prefix => {
                if prefix {
                    // ^b ^b sends a literal ^b, as in tmux.
                    self.set_prefix(cid, false);
                    self.send_focused(b"\x02");
                } else {
                    self.set_prefix(cid, true);
                }
            }
            Token::Raw(bytes) if prefix => {
                self.set_prefix(cid, false);
                let (key, rest) = if bytes.first() == Some(&0x1b) {
                    (bytes.as_slice(), &[][..])
                } else {
                    bytes.split_at(1)
                };
                self.prefix_command(cid, prefix_key(key));
                if !rest.is_empty() {
                    self.send_focused(rest);
                }
            }
            Token::Raw(bytes) => {
                if paste {
                    let target = self.clients.get(&cid).and_then(|c| c.paste_target);
                    if let Some(p) = target.and_then(|t| self.panes.get_mut(&t)) {
                        p.write(&bytes);
                    }
                    return;
                }
                if let Some(p) = self.focused()
                    && p.term.grid().display_offset() > 0
                {
                    p.term.scroll_display(Scroll::Bottom);
                    p.dirty = true;
                    self.dirty = true;
                }
                self.send_focused(&bytes);
            }
            Token::PasteStart | Token::PasteEnd => {
                let start = matches!(t, Token::PasteStart);
                let focus = self.focus;
                if let Some(c) = self.clients.get_mut(&cid) {
                    c.paste = start;
                    c.paste_target = start.then_some(focus);
                }
                let marker: &[u8] = if start { b"\x1b[200~" } else { b"\x1b[201~" };
                if let Some(p) = self.panes.get_mut(&focus) {
                    // Programs that never asked for bracketed paste would see the markers as typed text.
                    if p.term.mode().contains(TermMode::BRACKETED_PASTE) {
                        p.write(marker);
                    }
                }
            }
            Token::Mouse {
                button,
                x,
                y,
                press,
            } => self.mouse(button, x, y, press),
            Token::Osc(_) => {}
        }
    }

    fn set_prefix(&mut self, cid: ClientId, on: bool) {
        if let Some(c) = self.clients.get_mut(&cid) {
            c.prefix = on;
        }
        self.dirty = true;
    }

    fn send_focused(&mut self, bytes: &[u8]) {
        if let Some(p) = self.focused() {
            p.write(bytes);
        }
    }

    fn prefix_command(&mut self, cid: ClientId, key: PrefixKey) {
        match key {
            PrefixKey::Char('%') => self.split_focused(Split::Horizontal),
            PrefixKey::Char('"') => self.split_focused(Split::Vertical),
            PrefixKey::Char('x') => {
                let f = self.focus;
                if let Some(p) = self.panes.get_mut(&f) {
                    p.kill();
                }
            }
            PrefixKey::Char('z') => {
                self.zoom = !self.zoom;
                self.relayout();
            }
            PrefixKey::Char('o') => {
                let ids: Vec<PaneId> = self.panes.keys().copied().collect();
                if let Some(pos) = ids.iter().position(|p| *p == self.focus) {
                    self.focus = ids[(pos + 1) % ids.len()];
                    self.zoom = false;
                    self.relayout();
                }
            }
            PrefixKey::Char('d') => {
                if let Some(mut c) = self.clients.remove(&cid) {
                    let _ = proto::write_frame(&mut c.stream, proto::EXIT, b"detached");
                }
                self.fit_size();
            }
            PrefixKey::Char('[') => {
                if let Some(p) = self.focused() {
                    p.term.scroll_display(Scroll::PageUp);
                    p.dirty = true;
                }
                self.dirty = true;
            }
            PrefixKey::Arrow(dir, false) => {
                let mut all = Vec::new();
                if let Some(l) = &self.layout {
                    l.panes(self.area(), &mut all);
                }
                if let Some(n) = neighbor(&all, self.focus, dir) {
                    self.focus = n;
                    self.zoom = false;
                    self.relayout();
                }
            }
            PrefixKey::Arrow(dir, true) => {
                let f = self.focus;
                if let Some(l) = &mut self.layout
                    && l.nudge(f, dir, 0.05)
                {
                    self.relayout();
                }
            }
            _ => {}
        }
    }

    fn split_focused(&mut self, dir: Split) {
        let spawn = Spawn {
            argv: Vec::new(),
            cwd: self.first_spawn.cwd.clone(),
        };
        let target = self.focus;
        if let Err(e) = self.spawn_pane(Some(target), dir, &spawn) {
            log(&format!("split: {e:#}"));
        }
    }

    fn pane_at(&self, x: u16, y: u16) -> Option<(PaneId, Rect)> {
        self.rects.iter().copied().find(|(_, r)| r.contains(x, y))
    }

    fn mouse(&mut self, button: u16, x: u16, y: u16, press: bool) {
        let wheel = button & 64 != 0;
        let motion = button & 32 != 0;
        let btn = button & 3;

        if let Some(border) = self.drag.clone() {
            if motion {
                let pos = match border.dir {
                    Split::Horizontal => x,
                    Split::Vertical => y,
                };
                if let Some(l) = &mut self.layout
                    && l.drag(&border, pos)
                {
                    self.relayout();
                }
            } else if !press {
                self.drag = None;
            }
            return;
        }

        if press && !motion && !wheel && btn == 0 && !self.zoom {
            let area = self.area();
            if let Some(b) = self.layout.as_ref().and_then(|l| l.border_at(area, x, y)) {
                self.drag = Some(b);
                return;
            }
        }

        let target = if motion || !press {
            self.mouse_down
                .or_else(|| self.pane_at(x, y).map(|(p, _)| p))
        } else {
            self.pane_at(x, y).map(|(p, _)| p)
        };
        let Some(id) = target else { return };
        let Some(rect) = self.rects.iter().find(|(p, _)| *p == id).map(|(_, r)| *r) else {
            return;
        };
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let mode = *pane.term.mode();
        let wants_mouse = mode.intersects(TermMode::MOUSE_MODE);
        let lx = x.saturating_sub(rect.x).min(rect.w.saturating_sub(1));
        let ly = y.saturating_sub(rect.y).min(rect.h.saturating_sub(1));

        if wheel {
            if wants_mouse {
                pane.write(&encode_mouse(mode, button, lx, ly, true));
            } else if mode.contains(TermMode::ALT_SCREEN)
                && mode.contains(TermMode::ALTERNATE_SCROLL)
            {
                let up = btn == 0;
                let key: &[u8] = match (up, mode.contains(TermMode::APP_CURSOR)) {
                    (true, true) => b"\x1bOA",
                    (true, false) => b"\x1b[A",
                    (false, true) => b"\x1bOB",
                    (false, false) => b"\x1b[B",
                };
                for _ in 0..3 {
                    pane.write(key);
                }
            } else {
                let delta = if btn == 0 { 3 } else { -3 };
                pane.term.scroll_display(Scroll::Delta(delta));
                pane.dirty = true;
                self.dirty = true;
            }
            return;
        }

        if press && !motion {
            self.mouse_down = Some(id);
            if self.focus != id {
                self.focus = id;
                self.dirty = true;
            }
            if wants_mouse {
                pane.write(&encode_mouse(mode, button, lx, ly, true));
            }
            return;
        }

        if motion {
            let report = mode.contains(TermMode::MOUSE_MOTION)
                || (mode.contains(TermMode::MOUSE_DRAG) && self.mouse_down.is_some());
            if report {
                pane.write(&encode_mouse(mode, button, lx, ly, true));
            }
            return;
        }

        // Release.
        if wants_mouse {
            pane.write(&encode_mouse(mode, button, lx, ly, false));
        }
        self.mouse_down = None;
    }

    fn compose(&mut self) -> Frame {
        let (cols, rows) = self.size;
        let mut frame = Frame::new(cols, rows);
        let area = self.area();
        let focus_rect = self
            .rects
            .iter()
            .find(|(p, _)| *p == self.focus)
            .map_or(area, |(_, r)| *r);
        for (id, rect) in &self.rects {
            if let Some(p) = self.panes.get(id) {
                draw_pane(&mut frame, p, *rect, *id == self.focus);
            }
        }
        if !self.zoom {
            let mut borders = Vec::new();
            if let Some(l) = &self.layout {
                l.borders(area, &mut borders);
            }
            draw_borders(&mut frame, &borders, focus_rect);
        }
        for p in self.panes.values_mut() {
            p.dirty = false;
        }
        frame
    }

    fn status(&self, frame: &mut Frame, prefix: bool) {
        let y = frame.rows.saturating_sub(1);
        let base = Style {
            fg: Col::Idx(15),
            bg: Col::Idx(236),
            attrs: 0,
        };
        for x in 0..frame.cols {
            frame.text(x, y, " ", base);
        }
        let mut x = frame.text(
            0,
            y,
            " capi-mux ",
            Style {
                fg: Col::Idx(0),
                bg: Col::Idx(2),
                attrs: 1,
            },
        );
        if prefix {
            x = frame.text(
                x,
                y,
                " ^b ",
                Style {
                    fg: Col::Idx(0),
                    bg: Col::Idx(3),
                    attrs: 1,
                },
            );
        }
        let bell = self
            .bell
            .filter(|(_, t)| t.elapsed() < Duration::from_secs(3))
            .map(|(p, _)| p);
        for (id, p) in &self.panes {
            let mut style = base;
            if *id == self.focus {
                style.bg = Col::Idx(24);
                style.attrs = 1;
            }
            if Some(*id) == bell {
                style.bg = Col::Idx(1);
            }
            let title: String = p.title.chars().take(24).collect();
            let label = format!(
                " {id}:{title}{} ",
                if self.zoom && *id == self.focus {
                    " Z"
                } else {
                    ""
                }
            );
            x = frame.text(x + 1, y, &label, style);
        }
        let hint = "^b % \" split  ^b ←→ focus  ^b ^←→ size  drag borders  ^b z zoom  ^b d detach ";
        let hint_w = crate::render::sat_u16(hint.chars().count());
        if frame.cols > x + hint_w + 1 {
            frame.text(
                frame.cols - hint_w,
                y,
                hint,
                Style {
                    fg: Col::Idx(245),
                    ..base
                },
            );
        }
    }

    fn outer_modes(&self) -> OuterModes {
        let Some(p) = self.panes.get(&self.focus) else {
            return OuterModes::default();
        };
        let m = *p.term.mode();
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
        OuterModes {
            kitty,
            app_cursor: m.contains(TermMode::APP_CURSOR),
            app_keypad: m.contains(TermMode::APP_KEYPAD),
            mouse_motion: m.contains(TermMode::MOUSE_MOTION),
        }
    }

    fn render(&mut self) {
        self.last_render = Instant::now();
        self.dirty = false;
        if self.clients.is_empty() || self.panes.is_empty() {
            return;
        }
        let base = self.compose();
        let modes = self.outer_modes();
        let mut dead = Vec::new();
        let ids: Vec<ClientId> = self.clients.keys().copied().collect();
        for id in ids {
            let prefix = self.clients.get(&id).is_some_and(|c| c.prefix);
            let Some(size) = self.clients.get(&id).and_then(|c| c.size) else {
                continue;
            };
            let mut frame = base.clone();
            self.status(&mut frame, prefix);
            let Some(c) = self.clients.get_mut(&id) else {
                continue;
            };
            let mut out = String::new();
            // The outer terminal encodes keys; it must encode them the way the focused program
            // asked its own terminal to (kitty protocol for Shift+Enter, cursor-key mode for arrows).
            if c.modes != Some(modes) {
                let _ = write!(out, "\x1b[={};1u", modes.kitty);
                out.push_str(if modes.app_cursor {
                    "\x1b[?1h"
                } else {
                    "\x1b[?1l"
                });
                out.push_str(if modes.app_keypad { "\x1b=" } else { "\x1b>" });
                out.push_str(if modes.mouse_motion {
                    "\x1b[?1003h"
                } else {
                    "\x1b[?1003l\x1b[?1002h"
                });
                c.modes = Some(modes);
            }
            if size != (frame.cols, frame.rows) && c.prev.is_none() {
                // A bigger client than the session shows blank space outside it.
                out.push_str("\x1b[0m\x1b[H\x1b[2J");
            }
            out.push_str(&crate::render::diff(c.prev.as_ref(), &frame));
            if proto::write_frame(&mut c.stream, proto::OUTPUT, out.as_bytes()).is_err() {
                dead.push(id);
                continue;
            }
            c.prev = Some(frame);
        }
        for id in dead {
            self.clients.remove(&id);
        }
        if self
            .bell
            .is_some_and(|(_, t)| t.elapsed() < Duration::from_secs(3))
        {
            // Repaint once more after the bell highlight expires.
            self.dirty = true;
            self.last_render = Instant::now() + Duration::from_millis(500);
        }
    }
}

/// The server's stderr is its log file (see `capi-mux` start-up); nothing else writes there.
#[allow(clippy::print_stderr)]
fn log(msg: &str) {
    eprintln!("{msg}");
}

fn encode_mouse(mode: TermMode, button: u16, x: u16, y: u16, press: bool) -> Vec<u8> {
    if mode.contains(TermMode::SGR_MOUSE) {
        let end = if press { 'M' } else { 'm' };
        format!("\x1b[<{};{};{}{}", button, x + 1, y + 1, end).into_bytes()
    } else {
        // Legacy X10 encoding: release has no button, coordinates are capped at 223.
        let b = if press { button } else { 3 | (button & !3) };
        let enc = |v: u16| u8::try_from(32 + v).unwrap_or(255);
        vec![0x1b, b'[', b'M', enc(b), enc(x + 1), enc(y + 1)]
    }
}

/// Connects, retrying briefly: a refused connect is not proof that no server is there.
pub fn connect(socket: &Path) -> io::Result<UnixStream> {
    let mut last = None;
    for _ in 0..5 {
        match UnixStream::connect(socket) {
            Ok(s) => return Ok(s),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(e),
            Err(e) => last = Some(e),
        }
        thread::sleep(Duration::from_millis(40));
    }
    Err(last.unwrap_or_else(|| io::Error::other("connect failed")))
}
