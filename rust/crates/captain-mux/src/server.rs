//! The mux server: owns every pty, its emulator and the layout, and composes the screen.
//! Same split as tmux and herdr; clients only relay bytes.
//!
//! One thread runs all state; pty readers and client readers feed it through a bounded channel,
//! so a flooding program is slowed by backpressure instead of growing memory.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::io;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, SyncSender};
use std::thread;
use std::time::{Duration, Instant};

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::term::TermMode;
use alacritty_terminal::vte::ansi::Rgb;
use anyhow::{Context, Result};

use crate::control::{
    ControlError, ErrorCode, LayoutSpec, PaneInfo, PaneSpec, Reply, Request, Response, Size,
    Target, WindowInfo, WindowTarget,
};
use crate::input::{PrefixKey, Token, Tokenizer, prefix_key};
use crate::layout::{Border, Node, PaneId, Rect, Split, SplitSize, neighbor};
use crate::pane::{Pane, PaneEvent, Spawn};
use crate::persist::{self, Saved, SavedPane, SavedWindow};
use crate::proto::{self, Hello, Resize};
use crate::render::{Col, Frame, Style, draw_borders, draw_pane};
use crate::screen::{CopyAction, OuterColors, kitty_flags};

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
/// How often the layout (and each shell's directory, which changes without telling us) is saved.
const SAVE_INTERVAL: Duration = Duration::from_secs(2);

#[derive(Default, Clone, Copy, PartialEq, Eq)]
struct OuterModes {
    kitty: u8,
    app_cursor: bool,
    app_keypad: bool,
    mouse_motion: bool,
}

/// Frames to one client, written by its own thread. The server never blocks on a client: one
/// that stops reading (a stuck terminal, a test that never reads) would otherwise freeze every
/// pane once its socket buffer is full, which on macOS is only a few KiB.
struct ClientOut {
    tx: SyncSender<(u8, Vec<u8>)>,
    thread: Option<thread::JoinHandle<()>>,
}

#[derive(Debug, PartialEq, Eq)]
enum SendError {
    /// The client is behind; this frame was dropped.
    Full,
    Gone,
}

impl ClientOut {
    fn new(id: ClientId, mut stream: UnixStream) -> ClientOut {
        let (tx, rx) = mpsc::sync_channel::<(u8, Vec<u8>)>(64);
        // Bounds how long a server that is exiting waits for a client that stopped reading.
        let _ = stream.set_write_timeout(Some(Duration::from_secs(2)));
        let thread = thread::Builder::new()
            .name(format!("client-out-{id}"))
            .spawn(move || {
                for (kind, payload) in rx {
                    if proto::write_frame(&mut stream, kind, &payload).is_err() {
                        return;
                    }
                }
            })
            .ok();
        ClientOut { tx, thread }
    }

    /// Waits until everything queued (an EXIT frame, say) is written or the client is gone.
    fn finish(self) {
        drop(self.tx);
        if let Some(t) = self.thread {
            let _ = t.join();
        }
    }

    fn send(&self, kind: u8, payload: &[u8]) -> Result<(), SendError> {
        self.tx
            .try_send((kind, payload.to_vec()))
            .map_err(|e| match e {
                mpsc::TrySendError::Full(_) => SendError::Full,
                mpsc::TrySendError::Disconnected(_) => SendError::Gone,
            })
    }
}

struct Client {
    stream: ClientOut,
    tok: Tokenizer,
    prefix: bool,
    paste: bool,
    size: Option<(u16, u16)>,
    prev: Option<Frame>,
    modes: Option<OuterModes>,
    /// Bytes for the pane that typed during a paste, kept so the paste reaches one pane only.
    paste_target: Option<PaneId>,
}

/// A full-screen arrangement of panes; clients show one window at a time (`^b 0`–`9`).
#[derive(Debug)]
struct Window {
    name: String,
    tag: Option<String>,
    layout: Node,
    focus: PaneId,
    zoom: bool,
    /// The pane that had focus when this window was opened and shown (a bound key or a
    /// `NewWindow` that selects it): shown again when the window closes (#264; a form opened
    /// from Home returns Home).
    opener: Option<PaneId>,
}

#[allow(missing_debug_implementations)] // owns panes, which have no useful Debug
pub struct Server {
    panes: BTreeMap<PaneId, Pane>,
    windows: Vec<Window>,
    active: usize,
    rects: Vec<(PaneId, Rect)>,
    next_pane: PaneId,
    clients: BTreeMap<ClientId, Client>,
    size: (u16, u16),
    colors: OuterColors,
    first_spawn: Spawn,
    socket: PathBuf,
    tx: SyncSender<Ev>,
    drag: Option<Border>,
    mouse_down: Option<PaneId>,
    /// Pane in which a mouse text selection is being dragged.
    selecting: Option<PaneId>,
    dirty: bool,
    last_render: Instant,
    bell: Option<(PaneId, Instant)>,
    /// Where the layout is saved; `None` = not saved.
    state: Option<PathBuf>,
    /// What was last written, so an unchanged layout is not rewritten every interval.
    saved: String,
    last_save: Instant,
    /// Set when a program is killed by a signal: at logout or shutdown every pane dies that way,
    /// and saving the emptied layout would lose the one we want back. Cleared by the next input.
    hold_save: bool,
    /// Panes put back from a saved layout that nobody has respawned yet.
    restored: BTreeSet<PaneId>,
    /// The pane last told it has focus (xterm focus reporting, DECSET 1004), and whether it had
    /// asked to be told.
    focus_told: (Option<PaneId>, bool),
    bindings: BTreeMap<char, Binding>,
    focus_names: Vec<(String, String)>,
    home: Option<String>,
}

/// Server settings beyond the socket.
#[derive(Debug, Clone, Default)]
pub struct Options {
    /// Save the layout here and restore it when the server starts.
    pub state: Option<PathBuf>,
    /// Prefix keys the caller binds, before the built-in ones: `^b <key>` opens the program in a
    /// window of its own, which closes when it exits (like tmux `bind-key … new-window cmd`).
    pub bindings: BTreeMap<char, Binding>,
    /// (tag prefix, text): the status bar names the focused pane by its tag, in a highlight, so
    /// which pane takes the keys is plain to see; one shared border can't tell sides apart.
    pub focus_names: Vec<(String, String)>,
    /// Alt+H, no prefix, focuses the pane with this tag (Luke 12/20: ^b to get home was too
    /// hard). Unset, or the tag is gone, the key reaches the pane as typed.
    pub home: Option<String>,
}

/// What a bound prefix key opens. The program gets `CAPTAIN_MUX_FROM`: the tag (or else the
/// index) of the window the key was pressed in, so it can act on what the person was looking at.
#[derive(Debug, Clone, Default)]
pub struct Binding {
    pub name: Option<String>,
    pub pane: PaneSpec,
    /// Shown in the status bar only when it has room for every key of this rank or above
    /// (0 first to go, 3 kept with `^b d detach`). A key the bar has no room for keeps working.
    pub bar_rank: u8,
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
    run_with(socket, &Options::default())
}

pub fn run_with(socket: &Path, opts: &Options) -> Result<()> {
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

    let mut server = Server {
        panes: BTreeMap::new(),
        windows: Vec::new(),
        active: 0,
        rects: Vec::new(),
        next_pane: 1,
        clients: BTreeMap::new(),
        size: (80, 24),
        colors: OuterColors::default(),
        socket: socket.to_path_buf(),
        first_spawn: Spawn {
            argv: Vec::new(),
            cwd: None,
            env: Vec::new(),
        },
        tx,
        drag: None,
        mouse_down: None,
        selecting: None,
        dirty: false,
        last_render: Instant::now(),
        bell: None,
        state: opts.state.clone(),
        saved: String::new(),
        last_save: Instant::now(),
        hold_save: false,
        restored: BTreeSet::new(),
        focus_told: (None, false),
        bindings: opts.bindings.clone(),
        focus_names: opts.focus_names.clone(),
        home: opts.home.clone(),
    };
    if let Some(saved) = opts.state.as_deref().and_then(persist::load) {
        server.restore(saved);
    }
    let result = server.main_loop(&rx);
    server.save();
    for (_, c) in std::mem::take(&mut server.clients) {
        c.stream.finish();
    }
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
            } else if self.state.is_some() {
                SAVE_INTERVAL.saturating_sub(self.last_save.elapsed())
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
            if !self.windows.is_empty() {
                started = true;
            }
            self.report_focus();
            if started && self.windows.is_empty() {
                for c in self.clients.values_mut() {
                    let _ = c.stream.send(proto::EXIT, b"all panes closed");
                }
                return Ok(());
            }
            if self.dirty && self.last_render.elapsed() >= FRAME_INTERVAL {
                self.render();
            }
            if self.last_save.elapsed() >= SAVE_INTERVAL {
                self.save();
            }
        }
    }

    fn snapshot(&self) -> Saved {
        let windows = self
            .windows
            .iter()
            .map(|w| SavedWindow {
                name: w.name.clone(),
                tag: w.tag.clone(),
                layout: w.layout.clone(),
                focus: w.focus,
                zoom: w.zoom,
                panes: w
                    .layout
                    .leaves()
                    .into_iter()
                    .filter_map(|id| self.panes.get(&id))
                    .map(|p| {
                        let pane = SavedPane {
                            tag: p.tag.clone(),
                            cwd: p.cwd().map(|c| c.to_string_lossy().into_owned()),
                            no_split: p.no_split,
                        };
                        (p.id, pane)
                    })
                    .collect(),
            })
            .collect();
        Saved::new(self.active, windows)
    }

    fn save(&mut self) {
        self.last_save = Instant::now();
        let Some(path) = self.state.clone() else {
            return;
        };
        if self.hold_save {
            return;
        }
        let Ok(json) = serde_json::to_string(&self.snapshot()) else {
            return;
        };
        if json == self.saved {
            return;
        }
        match persist::store(&path, &json) {
            Ok(()) => self.saved = json,
            Err(e) => log(&format!("save layout to {}: {e}", path.display())),
        }
    }

    /// Puts saved windows back, each pane a login shell in its old directory. Panes that will not
    /// start are dropped; a window with none left is dropped.
    fn restore(&mut self, saved: Saved) {
        for sw in saved.windows {
            let mut layout = sw.layout;
            let mut started = Vec::new();
            for id in layout.leaves() {
                self.next_pane = self.next_pane.max(id.saturating_add(1));
                let sp = sw.panes.get(&id).cloned().unwrap_or_default();
                let tag = sp.tag.filter(|t| self.check_tag(Some(t)).is_ok());
                let spec = PaneSpec {
                    cwd: sp.cwd.filter(|c| Path::new(c).is_dir()),
                    tag,
                    no_split: Some(sp.no_split),
                    ..PaneSpec::default()
                };
                match self.start_pane(id, &spec, &layout) {
                    Ok(()) => started.push(id),
                    Err(e) => {
                        log(&format!("restore pane {id}: {}", e.message));
                        if layout != Node::Leaf(id) {
                            layout.remove(id);
                        }
                    }
                }
            }
            if started.is_empty() {
                continue;
            }
            let focus = if started.contains(&sw.focus) {
                sw.focus
            } else {
                started[0]
            };
            self.restored.extend(started);
            self.windows.push(Window {
                name: sw.name,
                tag: sw
                    .tag
                    .filter(|t| self.windows.iter().all(|w| w.tag.as_ref() != Some(t))),
                layout,
                focus,
                zoom: sw.zoom,
                opener: None,
            });
        }
        if !self.windows.is_empty() {
            self.active = saved.active.min(self.windows.len() - 1);
            self.select_window(self.active);
            self.relayout();
        }
    }

    fn handle(&mut self, ev: Ev) {
        match ev {
            Ev::Pane(p) => self.handle_pane(p),
            Ev::ClientNew(id, stream) => {
                self.clients.insert(
                    id,
                    Client {
                        stream: ClientOut::new(id, stream),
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
            PaneEvent::Output(serial, bytes) => {
                if let Some(p) = self.panes.values_mut().find(|p| p.serial == serial) {
                    let out = p.feed(&bytes);
                    if out.bell {
                        self.bell = Some((p.id, Instant::now()));
                    }
                    self.dirty = true;
                    // The real terminal raises the notification (Dock bounce, banner), as it
                    // would for the program without us in between.
                    let mut pass = out.notify.concat();
                    if out.bell {
                        pass.push(0x07);
                    }
                    if !pass.is_empty() {
                        // Only attached terminals: a control connection expects just its reply.
                        for c in self.clients.values_mut().filter(|c| c.size.is_some()) {
                            let _ = c.stream.send(proto::OUTPUT, &pass);
                        }
                    }
                }
            }
            PaneEvent::Exited(serial) => {
                if let Some(id) = self
                    .panes
                    .values()
                    .find(|p| p.serial == serial)
                    .map(|p| p.id)
                {
                    let killed = self
                        .panes
                        .get_mut(&id)
                        .and_then(Pane::exit_status)
                        .is_some_and(|e| e.signal.is_some());
                    if killed {
                        self.hold_save = true;
                    }
                    self.close_pane(id);
                }
            }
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
                    c.size = Some(proto::clamp_size(hello.cols, hello.rows));
                }
                if self.windows.is_empty() {
                    self.first_spawn.cwd = hello.cwd.map(PathBuf::from);
                }
                self.fit_size();
                if self.windows.is_empty() {
                    let layout = hello.layout.unwrap_or_else(|| {
                        LayoutSpec::Pane(PaneSpec {
                            argv: hello.argv,
                            ..PaneSpec::default()
                        })
                    });
                    if let Err(e) = self.new_window(None, None, &layout, true) {
                        log(&format!("first window: {e}"));
                        if let Some(c) = self.clients.get(&id) {
                            let _ = c
                                .stream
                                .send(proto::EXIT, format!("could not start: {e}").as_bytes());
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
                    c.size = Some(proto::clamp_size(r.cols, r.rows));
                    c.prev = None;
                }
                self.fit_size();
            }
            proto::INPUT => {
                self.hold_save = false;
                self.client_input(id, payload);
            }
            proto::CONTROL => {
                self.hold_save = false;
                let resp: Response = match serde_json::from_slice::<Request>(payload) {
                    Ok(req) => {
                        let changes = !matches!(req, Request::List);
                        let resp = self.control(req);
                        // Saved before the reply: a caller that sees Ok can rely on the layout
                        // surviving a crash right after.
                        if changes && resp.is_ok() {
                            self.save();
                        }
                        resp
                    }
                    Err(e) => Err(ControlError {
                        code: ErrorCode::Invalid,
                        message: e.to_string(),
                    }),
                };
                // A control connection is one request; dropping it closes the socket.
                if let Some(c) = self.clients.remove(&id)
                    && let Ok(body) = serde_json::to_vec(&resp)
                {
                    let _ = c.stream.send(proto::CONTROL_REPLY, &body);
                }
            }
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

    fn win(&self) -> Option<&Window> {
        self.windows.get(self.active)
    }

    fn win_mut(&mut self) -> Option<&mut Window> {
        self.windows.get_mut(self.active)
    }

    fn layout(&self) -> Option<&Node> {
        self.win().map(|w| &w.layout)
    }

    fn layout_mut(&mut self) -> Option<&mut Node> {
        self.win_mut().map(|w| &mut w.layout)
    }

    fn focus(&self) -> PaneId {
        self.win().map_or(0, |w| w.focus)
    }

    /// Tells panes that asked (DECSET 1004) when they gain or lose focus, as xterm does. With no
    /// client attached nobody is looking, so no pane has focus: an agent pane hands its run back
    /// when the person leaves it or detaches (V2-RUST §4.3). A pane that turns reporting on while
    /// it has focus is told at once: a pane opened in a new window asks only after it started, and
    /// would otherwise not learn it has focus until it lost it.
    fn report_focus(&mut self) {
        let now = (!self.clients.is_empty())
            .then(|| self.focus())
            .filter(|id| self.panes.contains_key(id));
        let asks = |p: &Pane| p.screen.mode().contains(TermMode::FOCUS_IN_OUT);
        let now_asks = now.and_then(|id| self.panes.get(&id)).is_some_and(asks);
        if self.focus_told == (now, now_asks) {
            return;
        }
        let (old, old_asked) = self.focus_told;
        if old != now
            && let Some(p) = old.and_then(|id| self.panes.get_mut(&id))
            && asks(p)
        {
            p.write(b"\x1b[O");
        }
        if now_asks
            && (old != now || !old_asked)
            && let Some(p) = now.and_then(|id| self.panes.get_mut(&id))
        {
            p.write(b"\x1b[I");
        }
        self.focus_told = (now, now_asks);
    }

    fn zoomed(&self) -> bool {
        self.win().is_some_and(|w| w.zoom)
    }

    fn set_zoom(&mut self, on: bool) {
        if let Some(w) = self.win_mut() {
            w.zoom = on;
        }
        self.relayout();
    }

    fn window_of(&self, id: PaneId) -> Option<usize> {
        self.windows.iter().position(|w| w.layout.contains(id))
    }

    /// Focuses a pane, switching to its window if needed.
    fn set_focus(&mut self, id: PaneId) {
        let Some(wi) = self.window_of(id) else { return };
        if wi != self.active {
            self.select_window(wi);
        }
        if let Some(w) = self.windows.get_mut(wi)
            && w.focus != id
        {
            w.focus = id;
            w.zoom = false;
            self.relayout();
        }
        self.dirty = true;
    }

    fn select_window(&mut self, index: usize) {
        if index < self.windows.len() && index != self.active {
            self.active = index;
            self.drag = None;
            self.mouse_down = None;
            for c in self.clients.values_mut() {
                // A different window shares few cells with the old one; repaint from scratch.
                c.prev = None;
            }
            self.relayout();
        }
    }

    /// Sizes every window's panes, not only the shown one: an agent in a background window
    /// must already draw at the width it will be seen at.
    fn relayout(&mut self) {
        let area = self.area();
        let mut active_rects = Vec::new();
        for (i, w) in self.windows.iter().enumerate() {
            let mut rects = Vec::new();
            if w.zoom {
                rects.push((w.focus, area));
            } else {
                w.layout.panes(area, &mut rects);
            }
            for (id, r) in &rects {
                if let Some(p) = self.panes.get_mut(id) {
                    p.resize(r.w, r.h);
                }
            }
            if i == self.active {
                active_rects = rects;
            }
        }
        self.rects = active_rects;
        self.dirty = true;
    }

    fn resolve(&self, t: &Target) -> Option<PaneId> {
        match t {
            Target::Id(id) => self.panes.contains_key(id).then_some(*id),
            Target::Tag(tag) => self
                .panes
                .values()
                .find(|p| p.tag.as_deref() == Some(tag.as_str()))
                .map(|p| p.id),
        }
    }

    fn resolve_window(&self, t: &WindowTarget) -> Option<usize> {
        match t {
            WindowTarget::Index(i) => (*i < self.windows.len()).then_some(*i),
            WindowTarget::Tag(tag) => self
                .windows
                .iter()
                .position(|w| w.tag.as_deref() == Some(tag.as_str())),
        }
    }

    fn spawn_of(&self, spec: &PaneSpec) -> Spawn {
        let mut env: Vec<(String, String)> = spec
            .env
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        // Programs in a pane (panels, `capi`) call back into the mux through these.
        env.push((
            "CAPTAIN_MUX_SOCKET".to_string(),
            self.socket.to_string_lossy().into_owned(),
        ));
        if let Some(tag) = &spec.tag {
            env.push(("CAPTAIN_MUX_TAG".to_string(), tag.clone()));
        }
        Spawn {
            argv: spec.argv.clone(),
            cwd: spec
                .cwd
                .as_ref()
                .map(PathBuf::from)
                .or_else(|| self.first_spawn.cwd.clone()),
            env,
        }
    }

    /// Starts a pane at the size its rectangle in `layout` will have, so the program's first
    /// paint is already right. The pane is not placed anywhere yet.
    fn start_pane(
        &mut self,
        id: PaneId,
        spec: &PaneSpec,
        layout: &Node,
    ) -> Result<(), ControlError> {
        let mut rects = Vec::new();
        layout.panes(self.area(), &mut rects);
        let (cols, rows) = rects
            .iter()
            .find(|(p, _)| *p == id)
            .map_or((80, 24), |(_, r)| (r.w, r.h));
        let spawn = self.spawn_of(spec);
        let mut pane =
            Pane::spawn(id, &spawn, cols, rows, self.colors, self.tx.clone()).map_err(|e| {
                ControlError {
                    code: ErrorCode::SpawnFailed,
                    message: format!("{e:#}"),
                }
            })?;
        pane.tag.clone_from(&spec.tag);
        pane.no_split = spec.no_split.unwrap_or(false);
        self.panes.insert(id, pane);
        Ok(())
    }

    fn check_tag(&self, tag: Option<&String>) -> Result<(), ControlError> {
        if let Some(t) = tag
            && self.panes.values().any(|p| p.tag.as_ref() == Some(t))
        {
            return Err(ControlError {
                code: ErrorCode::Invalid,
                message: format!("tag {t} is already used"),
            });
        }
        Ok(())
    }

    /// Builds a layout tree with fresh pane ids for every leaf.
    fn plan_layout(&mut self, spec: &LayoutSpec, leaves: &mut Vec<(PaneId, PaneSpec)>) -> Node {
        match spec {
            LayoutSpec::Pane(p) => {
                let id = self.next_pane;
                self.next_pane += 1;
                leaves.push((id, p.clone()));
                Node::Leaf(id)
            }
            LayoutSpec::Split {
                dir,
                size,
                first,
                second,
            } => Node::Split {
                dir: *dir,
                size: size.map_or(SplitSize::HALF, Size::to_split),
                a: Box::new(self.plan_layout(first, leaves)),
                b: Box::new(self.plan_layout(second, leaves)),
            },
        }
    }

    fn new_window(
        &mut self,
        name: Option<String>,
        tag: Option<String>,
        spec: &LayoutSpec,
        select: bool,
    ) -> Result<Reply, ControlError> {
        if let Some(t) = &tag
            && self.windows.iter().any(|w| w.tag.as_ref() == Some(t))
        {
            return Err(ControlError {
                code: ErrorCode::Invalid,
                message: format!("window tag {t} is already used"),
            });
        }
        let mut leaves = Vec::new();
        let layout = self.plan_layout(spec, &mut leaves);
        let mut seen = std::collections::BTreeSet::new();
        for (_, p) in &leaves {
            self.check_tag(p.tag.as_ref())?;
            if let Some(t) = &p.tag
                && !seen.insert(t.clone())
            {
                return Err(ControlError {
                    code: ErrorCode::Invalid,
                    message: format!("tag {t} is used twice"),
                });
            }
        }
        let mut started = Vec::new();
        for (id, p) in &leaves {
            if let Err(e) = self.start_pane(*id, p, &layout) {
                for id in started {
                    self.discard_pane(id);
                }
                return Err(e);
            }
            started.push(*id);
        }
        let name = name.unwrap_or_else(|| {
            leaves
                .first()
                .and_then(|(_, p)| p.argv.first())
                .map_or_else(
                    || "shell".to_string(),
                    |a| a.rsplit('/').next().unwrap_or(a).to_string(),
                )
        });
        let focus = leaves.first().map_or(0, |(id, _)| *id);
        let opener = select.then(|| self.win().map(|w| w.focus)).flatten();
        self.windows.push(Window {
            name,
            tag,
            layout,
            focus,
            zoom: false,
            opener,
        });
        let index = self.windows.len() - 1;
        if select || self.windows.len() == 1 {
            self.select_window(index);
            self.active = index;
        }
        self.relayout();
        Ok(Reply::Window {
            index,
            panes: leaves.iter().map(|(id, _)| *id).collect(),
        })
    }

    fn split(
        &mut self,
        target: PaneId,
        dir: Split,
        size: Option<Size>,
        before: bool,
        spec: &PaneSpec,
        focus: bool,
    ) -> Result<Reply, ControlError> {
        self.check_tag(spec.tag.as_ref())?;
        let wi = self
            .window_of(target)
            .ok_or_else(|| ControlError::not_found(format!("pane {target}")))?;
        let id = self.next_pane;
        self.next_pane += 1;
        let mut probe = self.windows[wi].layout.clone();
        let new_size = size.map_or(SplitSize::HALF, Size::to_split);
        probe.split_sized(target, dir, new_size, id, before);
        self.start_pane(id, spec, &probe)?;
        let w = &mut self.windows[wi];
        w.layout = probe;
        w.zoom = false;
        if focus {
            w.focus = id;
        }
        if focus && wi != self.active {
            self.select_window(wi);
        }
        self.relayout();
        Ok(Reply::Pane { id })
    }

    /// Removes a pane that never got a place (a half-built window).
    fn discard_pane(&mut self, id: PaneId) {
        if let Some(mut p) = self.panes.remove(&id) {
            p.kill();
            p.reap_later();
        }
    }

    fn close_pane(&mut self, id: PaneId) {
        if let Some(mut p) = self.panes.remove(&id) {
            p.kill();
            p.reap_later();
        }
        if let Some(wi) = self.window_of(id) {
            let w = &mut self.windows[wi];
            if w.layout == Node::Leaf(id) {
                let was_active = self.active == wi;
                let opener = self.windows.remove(wi).opener;
                if self.active > wi || self.active >= self.windows.len() {
                    self.active = self.active.saturating_sub(1);
                }
                if was_active && let Some(back) = opener.and_then(|p| self.window_of(p)) {
                    self.select_window(back);
                }
                for c in self.clients.values_mut() {
                    c.prev = None;
                }
            } else {
                // Focus moves to the pane that takes the space, as in tmux.
                let order = w.layout.leaves();
                let pos = order.iter().position(|p| *p == id).unwrap_or(0);
                w.layout.remove(id);
                if w.focus == id {
                    let rest: Vec<PaneId> = order.into_iter().filter(|p| *p != id).collect();
                    w.focus = rest.get(pos.saturating_sub(1)).copied().unwrap_or(0);
                    w.zoom = false;
                }
            }
        }
        if self.mouse_down == Some(id) {
            self.mouse_down = None;
        }
        self.drag = None;
        self.relayout();
    }

    fn control(&mut self, req: Request) -> Response {
        match req {
            Request::NewWindow {
                name,
                tag,
                layout,
                select,
            } => self.new_window(name, tag, &layout, select.unwrap_or(true)),
            Request::Split {
                target,
                dir,
                size,
                before,
                pane,
                focus,
            } => {
                let t = self
                    .resolve(&target)
                    .ok_or_else(|| ControlError::not_found(format!("pane {target:?}")))?;
                self.split(t, dir, size, before, &pane, focus.unwrap_or(true))
            }
            Request::Focus { target } => {
                let t = self
                    .resolve(&target)
                    .ok_or_else(|| ControlError::not_found(format!("pane {target:?}")))?;
                self.set_focus(t);
                Ok(Reply::Ok)
            }
            Request::SelectWindow { target } => {
                let i = self
                    .resolve_window(&target)
                    .ok_or_else(|| ControlError::not_found(format!("window {target:?}")))?;
                self.select_window(i);
                Ok(Reply::Ok)
            }
            Request::List => Ok(Reply::List {
                windows: self.list(),
            }),
            Request::Kill { target } => {
                let t = self
                    .resolve(&target)
                    .ok_or_else(|| ControlError::not_found(format!("pane {target:?}")))?;
                self.close_pane(t);
                Ok(Reply::Ok)
            }
            Request::Respawn { target, pane } => {
                let t = self
                    .resolve(&target)
                    .ok_or_else(|| ControlError::not_found(format!("pane {target:?}")))?;
                let mut spec = pane;
                // The pane keeps its tag unless the caller names a new one.
                if spec.tag.is_none() {
                    spec.tag = self.panes.get(&t).and_then(|p| p.tag.clone());
                } else if spec.tag != self.panes.get(&t).and_then(|p| p.tag.clone()) {
                    self.check_tag(spec.tag.as_ref())?;
                }
                let spawn = self.spawn_of(&spec);
                let colors = self.colors;
                let tx = self.tx.clone();
                let Some(p) = self.panes.get_mut(&t) else {
                    return Err(ControlError::not_found(format!("pane {t}")));
                };
                p.respawn(&spawn, colors, tx).map_err(|e| ControlError {
                    code: ErrorCode::SpawnFailed,
                    message: format!("{e:#}"),
                })?;
                p.tag = spec.tag;
                if let Some(n) = spec.no_split {
                    p.no_split = n;
                }
                self.restored.remove(&t);
                self.dirty = true;
                Ok(Reply::Pane { id: t })
            }
        }
    }

    fn list(&self) -> Vec<WindowInfo> {
        self.windows
            .iter()
            .enumerate()
            .map(|(index, w)| WindowInfo {
                index,
                name: w.name.clone(),
                tag: w.tag.clone(),
                active: index == self.active,
                panes: w
                    .layout
                    .leaves()
                    .into_iter()
                    .filter_map(|id| self.panes.get(&id))
                    .map(|p| {
                        let (cols, rows) = p.screen.size();
                        PaneInfo {
                            id: p.id,
                            tag: p.tag.clone(),
                            title: p.title.clone(),
                            cols,
                            rows,
                            focused: index == self.active && p.id == w.focus,
                            pid: p.pid(),
                            restored: self.restored.contains(&p.id),
                        }
                    })
                    .collect(),
            })
            .collect()
    }

    fn focused(&mut self) -> Option<&mut Pane> {
        let f = self.focus();
        self.panes.get_mut(&f)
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
                // Splits, windows and kills are on disk before the next key, not up to 2 s later.
                self.save();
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
                    && p.screen.copy_mode()
                {
                    let action = p.screen.copy_keys(&bytes);
                    p.dirty = true;
                    self.dirty = true;
                    if let CopyAction::Copy(text) = action {
                        self.copy(&text);
                    }
                    return;
                }
                if let Some(p) = self.focused() {
                    let mut changed = p.screen.clear_selection();
                    if p.screen.display_offset() > 0 {
                        p.screen.scroll(Scroll::Bottom);
                        changed = true;
                    }
                    if changed {
                        p.dirty = true;
                        self.dirty = true;
                    }
                }
                self.send_focused(&bytes);
            }
            Token::PasteStart | Token::PasteEnd => {
                let start = matches!(t, Token::PasteStart);
                let focus = self.focus();
                if let Some(c) = self.clients.get_mut(&cid) {
                    c.paste = start;
                    c.paste_target = start.then_some(focus);
                }
                let marker: &[u8] = if start { b"\x1b[200~" } else { b"\x1b[201~" };
                if let Some(p) = self.panes.get_mut(&focus) {
                    // Programs that never asked for bracketed paste would see the markers as typed text.
                    if p.screen.mode().contains(TermMode::BRACKETED_PASTE) {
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
            Token::Home(bytes) => {
                let home = self.home.clone().map(Target::Tag);
                match home.and_then(|t| self.resolve(&t)) {
                    Some(p) if !paste => {
                        self.set_prefix(cid, false);
                        self.set_focus(p);
                    }
                    _ => self.token(cid, Token::Raw(bytes)),
                }
            }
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
        if let PrefixKey::Char(c) = key
            && let Some(b) = self.bindings.get(&c).cloned()
        {
            self.run_binding(b);
            return;
        }
        match key {
            PrefixKey::Char('%') => self.split_focused(Split::Horizontal),
            PrefixKey::Char('"') => self.split_focused(Split::Vertical),
            PrefixKey::Char('x') => {
                let f = self.focus();
                if let Some(p) = self.panes.get_mut(&f) {
                    p.kill();
                }
            }
            PrefixKey::Char('z') => {
                let on = !self.zoomed();
                self.set_zoom(on);
            }
            PrefixKey::Char('o') => {
                let ids = self.layout().map(Node::leaves).unwrap_or_default();
                let f = self.focus();
                if let Some(pos) = ids.iter().position(|p| *p == f) {
                    self.set_focus(ids[(pos + 1) % ids.len()]);
                }
            }
            PrefixKey::Char('c') => {
                let spec = self.here();
                if let Err(e) = self.new_window(None, None, &LayoutSpec::Pane(spec), true) {
                    log(&format!("new window: {e}"));
                }
            }
            PrefixKey::Char('n') if !self.windows.is_empty() => {
                self.select_window((self.active + 1) % self.windows.len());
            }
            PrefixKey::Char('p') if !self.windows.is_empty() => {
                let n = self.windows.len();
                self.select_window((self.active + n - 1) % n);
            }
            PrefixKey::Char(c @ '0'..='9') => {
                let i = (c as usize) - ('0' as usize);
                self.select_window(i);
            }
            PrefixKey::Char('d') => {
                if let Some(c) = self.clients.remove(&cid) {
                    let _ = c.stream.send(proto::EXIT, b"detached");
                }
                self.fit_size();
            }
            PrefixKey::Char('[') => {
                if let Some(p) = self.focused() {
                    p.screen.copy_enter();
                    p.dirty = true;
                }
                self.dirty = true;
            }
            PrefixKey::Arrow(dir, false) => {
                let mut all = Vec::new();
                if let Some(l) = self.layout() {
                    l.panes(self.area(), &mut all);
                }
                if let Some(n) = neighbor(&all, self.focus(), dir) {
                    self.set_focus(n);
                }
            }
            PrefixKey::Arrow(dir, true) => {
                let f = self.focus();
                if let Some(l) = self.layout_mut()
                    && l.nudge(f, dir, 0.05)
                {
                    self.relayout();
                }
            }
            _ => {}
        }
    }

    /// A login shell in the focused pane's current directory, for `^b %`, `^b "` and `^b c`.
    fn run_binding(&mut self, b: Binding) {
        let mut spec = b.pane;
        if spec.cwd.is_none() {
            spec.cwd = self.here().cwd;
        }
        let from = self
            .windows
            .get(self.active)
            .map(|w| w.tag.clone().unwrap_or_else(|| self.active.to_string()));
        if let Some(from) = from {
            spec.env.insert("CAPTAIN_MUX_FROM".into(), from);
        }
        let opener = self.focus();
        if let Err(e) = self.new_window(b.name, None, &LayoutSpec::Pane(spec), true) {
            log(&format!("binding: {e}"));
        } else if let Some(w) = self.windows.last_mut() {
            w.opener = Some(opener);
        }
    }

    fn here(&self) -> PaneSpec {
        PaneSpec {
            cwd: self
                .panes
                .get(&self.focus())
                .and_then(Pane::cwd)
                .map(|p| p.to_string_lossy().into_owned()),
            ..PaneSpec::default()
        }
    }

    fn split_focused(&mut self, dir: Split) {
        // A no-split pane (a sidebar) passes the split to the biggest other pane on screen.
        let focus = self.focus();
        let splittable = |id: &PaneId| self.panes.get(id).is_some_and(|p| !p.no_split);
        let target = if splittable(&focus) {
            focus
        } else {
            let Some((id, _)) = self
                .rects
                .iter()
                .filter(|(id, _)| splittable(id))
                .max_by_key(|(_, r)| u32::from(r.w) * u32::from(r.h))
            else {
                return;
            };
            *id
        };
        let spec = PaneSpec {
            cwd: self
                .panes
                .get(&target)
                .and_then(Pane::cwd)
                .map(|p| p.to_string_lossy().into_owned()),
            ..PaneSpec::default()
        };
        if let Err(e) = self.split(target, dir, None, false, &spec, true) {
            log(&format!("split: {e}"));
        }
    }

    fn pane_at(&self, x: u16, y: u16) -> Option<(PaneId, Rect)> {
        self.rects.iter().copied().find(|(_, r)| r.contains(x, y))
    }

    /// Border drags; true if the event was one.
    fn mouse_border(&mut self, button: u16, x: u16, y: u16, press: bool) -> bool {
        let wheel = button & 64 != 0;
        let motion = button & 32 != 0;
        let btn = button & 3;
        if let Some(border) = self.drag.clone() {
            if motion {
                let pos = match border.dir {
                    Split::Horizontal => x,
                    Split::Vertical => y,
                };
                if let Some(l) = self.layout_mut()
                    && l.drag(&border, pos)
                {
                    self.relayout();
                }
            } else if !press {
                self.drag = None;
            }
            return true;
        }

        if press && !motion && !wheel && btn == 0 && !self.zoomed() {
            let area = self.area();
            if let Some(b) = self.layout().and_then(|l| l.border_at(area, x, y)) {
                self.drag = Some(b);
                return true;
            }
        }

        false
    }

    fn mouse(&mut self, button: u16, x: u16, y: u16, press: bool) {
        let wheel = button & 64 != 0;
        let motion = button & 32 != 0;
        let btn = button & 3;
        if self.mouse_border(button, x, y, press) {
            return;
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
        let cur_focus = self.focus();
        let active = self.active;
        let Some(pane) = self.panes.get_mut(&id) else {
            return;
        };
        let mode = pane.screen.mode();
        let wants_mouse = mode.intersects(TermMode::MOUSE_MODE);
        let lx = x.saturating_sub(rect.x).min(rect.w.saturating_sub(1));
        let ly = y.saturating_sub(rect.y).min(rect.h.saturating_sub(1));

        if wheel {
            if wheel_event(pane, mode, button, lx, ly) {
                self.dirty = true;
            }
            return;
        }

        // Text selection: in panes that don't take the mouse, or with Shift held (as in tmux and
        // most terminals, Shift overrides a program's mouse mode). Alt makes it a block.
        let shift = button & 4 != 0;
        if self.selecting == Some(id) {
            if motion {
                pane.screen.select_update(lx, ly);
                pane.dirty = true;
                self.dirty = true;
            } else if !press {
                let text = pane.screen.selection_text();
                if text.is_none() {
                    pane.screen.clear_selection();
                }
                self.selecting = None;
                self.mouse_down = None;
                self.dirty = true;
                if let Some(t) = text {
                    self.copy(&t);
                }
            }
            return;
        }
        if press && !motion && btn == 0 && (!wants_mouse || shift) {
            pane.screen.select_start(lx, ly, button & 8 != 0);
            pane.dirty = true;
            self.selecting = Some(id);
            self.mouse_down = Some(id);
            if cur_focus != id
                && let Some(w) = self.windows.get_mut(active)
            {
                w.focus = id;
            }
            // One selection at a time: clear the others.
            for p in self.panes.values_mut() {
                if p.id != id && p.screen.clear_selection() {
                    p.dirty = true;
                }
            }
            self.dirty = true;
            return;
        }

        if press && !motion {
            self.mouse_down = Some(id);
            if pane.screen.clear_selection() {
                pane.dirty = true;
            }
            if cur_focus != id
                && let Some(w) = self.windows.get_mut(active)
            {
                w.focus = id;
            }
            self.dirty = true;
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

    /// Puts text on the user's clipboard. OSC 52 reaches the clipboard of whatever terminal the
    /// client runs in (iTerm2, kitty, `WezTerm`…; Terminal.app ignores it), and on macOS `pbcopy`
    /// covers the machine the server runs on, which for a local session is the same one.
    fn copy(&mut self, text: &str) {
        let osc = format!("\x1b]52;c;{}\x07", base64(text.as_bytes()));
        for c in self.clients.values_mut().filter(|c| c.size.is_some()) {
            let _ = c.stream.send(proto::OUTPUT, osc.as_bytes());
        }
        if cfg!(target_os = "macos") {
            let text = text.to_string();
            let _ = thread::Builder::new().name("pbcopy".into()).spawn(move || {
                use std::io::Write as _;
                if let Ok(mut child) = std::process::Command::new("pbcopy")
                    .stdin(std::process::Stdio::piped())
                    .spawn()
                {
                    if let Some(mut stdin) = child.stdin.take() {
                        let _ = stdin.write_all(text.as_bytes());
                    }
                    let _ = child.wait();
                }
            });
        }
    }

    fn compose(&mut self) -> Frame {
        let focus = self.focus();
        let (cols, rows) = self.size;
        let mut frame = Frame::new(cols, rows);
        let area = self.area();
        let focus_rect = self
            .rects
            .iter()
            .find(|(p, _)| *p == focus)
            .map_or(area, |(_, r)| *r);
        for (id, rect) in &self.rects {
            if let Some(p) = self.panes.get(id) {
                draw_pane(&mut frame, &p.screen, *rect, *id == focus);
            }
        }
        if !self.zoomed() {
            let mut borders = Vec::new();
            if let Some(l) = self.layout() {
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
                fg: Col::Idx(250),
                bg: Col::Idx(239),
                attrs: 0,
            },
        );
        let copying = self
            .panes
            .get(&self.focus())
            .is_some_and(|p| p.screen.copy_mode());
        if copying {
            x = frame.text(
                x,
                y,
                " COPY ",
                Style {
                    fg: Col::Idx(0),
                    bg: Col::Idx(6),
                    attrs: 1,
                },
            );
        }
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
        for (i, w) in self.windows.iter().enumerate() {
            let mut style = base;
            if i == self.active {
                style.bg = Col::Idx(24);
                style.attrs = 1;
            }
            if bell.is_some_and(|b| w.layout.contains(b)) {
                style.bg = Col::Idx(1);
            }
            let name: String = w.name.chars().take(20).collect();
            let z = if i == self.active && w.zoom { " Z" } else { "" };
            x = frame.text(x + 1, y, &format!(" {i}:{name}{z} "), style);
        }
        x = self.focus_label(frame, x, y, base);
        let hint = if copying {
            "hjkl/wb move  ^u ^d page  g G top/end  v V ^v select  y copy  q quit ".to_owned()
        } else {
            self.keys_hint(frame.cols.saturating_sub(x + 1))
        };
        let hint_w = crate::render::str_width(&hint);
        if frame.cols > x + hint_w + 1 {
            frame.text(
                frame.cols - hint_w,
                y,
                &hint,
                Style {
                    fg: Col::Idx(245),
                    ..base
                },
            );
        }
    }

    /// The focused pane by its name from `focus_names`, highlighted; else its terminal title.
    fn focus_label(&self, frame: &mut Frame, x: u16, y: u16, base: Style) -> u16 {
        let focus = self.focus();
        let named = self.panes.get(&focus).and_then(|p| {
            let tag = p.tag.as_deref()?;
            self.focus_names
                .iter()
                .find(|(pre, _)| tag.starts_with(pre.as_str()))
        });
        if let Some((_, name)) = named {
            // Cyan = where the keys go, as the focused border; green is kept for success. Black
            // from the 256 cube: bold turns palette black into grey on many terminals.
            let style = Style {
                fg: Col::Idx(16),
                bg: Col::Idx(6),
                attrs: 1,
            };
            frame.text(x + 2, y, &format!(" {name} "), style)
        } else if let Some(p) = self.panes.get(&focus) {
            let title: String = p.title.chars().take(40).collect();
            frame.text(
                x + 2,
                y,
                &title,
                Style {
                    fg: Col::Idx(250),
                    ..base
                },
            )
        } else {
            x
        }
    }

    /// The prefix keys, with the caller's bindings under their window names: a key that only
    /// a binding opens (Captain's `^b h` 已归档) is otherwise found by no one (#264). When the
    /// bar is short, zoom and copy go first, then the window and focus keys.
    fn keys_hint(&self, room: u16) -> String {
        let mut parts: Vec<(u8, String)> = vec![
            (2, "^b % \" split".to_owned()),
            (1, "^b ←→ focus".to_owned()),
        ];
        if !self.bindings.contains_key(&'c') {
            parts.push((3, "^b c new".to_owned()));
        }
        for (k, b) in &self.bindings {
            parts.push((
                b.bar_rank.min(3),
                format!("^b {k} {}", b.name.as_deref().unwrap_or("open")),
            ));
        }
        parts.push((1, "^b 0-9 window".to_owned()));
        parts.push((0, "^b z zoom".to_owned()));
        parts.push((0, "^b [ copy".to_owned()));
        parts.push((3, "^b d detach".to_owned()));
        let join = |ps: &[(u8, String)]| {
            let mut h = ps
                .iter()
                .map(|(_, t)| t.as_str())
                .collect::<Vec<_>>()
                .join("  ");
            h.push(' ');
            h
        };
        for drop_below in 0..=3 {
            let kept: Vec<(u8, String)> = parts
                .iter()
                .filter(|(p, _)| *p >= drop_below)
                .cloned()
                .collect();
            let h = join(&kept);
            if crate::render::str_width(&h) <= room {
                return h;
            }
        }
        // Still too long: drop the caller's bindings from the last one, so `^b d detach` and the
        // first windows stay; a bar that does not fit is not drawn at all.
        let mut kept: Vec<(u8, String)> = parts.into_iter().filter(|(p, _)| *p >= 3).collect();
        while kept.len() > 1 && crate::render::str_width(&join(&kept)) > room {
            kept.remove(kept.len() - 2);
        }
        join(&kept)
    }

    fn outer_modes(&self) -> OuterModes {
        let Some(p) = self.panes.get(&self.focus()) else {
            return OuterModes::default();
        };
        let m = p.screen.mode();
        let kitty = kitty_flags(m);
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
            match c.stream.send(proto::OUTPUT, out.as_bytes()) {
                Ok(()) => c.prev = Some(frame),
                // The diff was dropped, so the client's screen is unknown: repaint it whole.
                Err(SendError::Full) => {
                    c.prev = None;
                    c.modes = None;
                    self.dirty = true;
                }
                Err(SendError::Gone) => dead.push(id),
            }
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

/// A wheel turn: to the program if it takes the mouse, as arrow keys on an alternate screen
/// that asked for that, else our own scrollback. True if the pane must be repainted.
fn wheel_event(pane: &mut Pane, mode: TermMode, button: u16, lx: u16, ly: u16) -> bool {
    // Low two bits are the button: 0 = wheel up, 1 = wheel down.
    let up = button.is_multiple_of(4);
    if mode.intersects(TermMode::MOUSE_MODE) {
        pane.write(&encode_mouse(mode, button, lx, ly, true));
        false
    } else if mode.contains(TermMode::ALT_SCREEN) && mode.contains(TermMode::ALTERNATE_SCROLL) {
        let key: &[u8] = match (up, mode.contains(TermMode::APP_CURSOR)) {
            (true, true) => b"\x1bOA",
            (true, false) => b"\x1b[A",
            (false, true) => b"\x1bOB",
            (false, false) => b"\x1b[B",
        };
        for _ in 0..3 {
            pane.write(key);
        }
        false
    } else {
        pane.screen.scroll(Scroll::Delta(if up { 3 } else { -3 }));
        pane.dirty = true;
        true
    }
}

/// Standard base64, for OSC 52.
fn base64(data: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(data.len().div_ceil(3) * 4);
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(T[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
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

#[cfg(test)]
mod tests {
    #[test]
    fn base64_matches_rfc4648() {
        assert_eq!(super::base64(b""), "");
        assert_eq!(super::base64(b"f"), "Zg==");
        assert_eq!(super::base64(b"fo"), "Zm8=");
        assert_eq!(super::base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(super::base64("中".as_bytes()), "5Lit");
    }
}
