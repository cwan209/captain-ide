//! The only code in the daemon that touches agent processes (TECH_DESIGN §4.4). Owns the pty (or pipes), the headless screen,
//! the raw log and the process-tree record. Knows nothing about tasks or the DB.

mod attach;
pub mod backend;
mod follow;
pub mod inbox;
pub mod keyframes;
mod last_look;
mod launch;
pub mod left_behind;
pub mod output;
pub mod proc_tree;
pub mod trust;
pub mod typed_lines;

use attach::{Client, SinkArc, wait_for_line};

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use captain_adapters::{ScreenProbe, SendAction};
use captain_protocol::{CaptainError, ErrorCode};
use nix::sys::signal::Signal;
use serde_json::Value;
use tokio::io::AsyncWriteExt as _;
use tokio::sync::watch;
use tokio_util::task::TaskTracker;

use crate::clock::Clock;
use crate::terminal::{Attached, TerminalHost, TerminalSink, encode_snapshot};
pub use backend::ProgramStatus;
pub use backend::{Backend, Exit, MuxBackend, PtyProcess, PtySpec, Screen};
use proc_tree::{ProcRecord, collect_tree, list_processes, signal_group};

pub const DEFAULT_SCROLLBACK: usize = 5000;
/// The largest side a client may give a run's terminal: the attach schema's bound.
pub const MAX_TERMINAL_SIZE: u16 = 1000;

/// How a run's process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ExitInfo {
    pub exit_code: Option<i32>,
    pub signal: Option<i32>,
    /// We asked it to stop, so the run is `killed`, not `exited`.
    pub stopped_by_us: bool,
}

/// What the runs service hears from the supervisor.
pub trait SupervisorHooks: Send + Sync {
    /// A parsed stdout line of a headless run (stream-json).
    fn stream_line(&self, run_id: &str, line: Value);
    /// New output reached the screen; the service decides whether to probe it.
    fn screen_changed(&self, run_id: &str);
    /// The process is gone and cleaned up; the state recorded now is final.
    fn exited(&self, run_id: &str, info: ExitInfo);
    /// The person submitted a line in a terminal (#343, #344); empty for an Enter without text.
    fn typed(&self, _run_id: &str, _line: String) {}
    /// The agent reported its own status over OSC 7501.
    fn program_status(&self, _run_id: &str, _status: ProgramStatus) {}
}

/// Claude's workspace trust (runs/trust.ts): whether a run in `dir` would stop at the trust
/// dialog, after Captain trusted the directories it created itself.
pub trait TrustGate: Send + Sync {
    fn blocked<'a>(&'a self, dir: &'a str) -> crate::BoxFuture<'a, bool>;
}

/// No trust checks (tests; the fake agent has no trust dialog).
#[derive(Debug, Default)]
pub struct NoTrustGate;

impl TrustGate for NoTrustGate {
    fn blocked<'a>(&'a self, _: &'a str) -> crate::BoxFuture<'a, bool> {
        Box::pin(async { false })
    }
}

pub struct SupervisorOptions {
    pub runs_dir: PathBuf,
    pub hooks: Arc<dyn SupervisorHooks>,
    pub backend: Arc<dyn Backend>,
    pub trust: Arc<dyn TrustGate>,
    pub clock: Clock,
    /// Stop: wait this long for a graceful exit, then SIGTERM, then SIGKILL (§6.2).
    pub grace: Duration,
    pub proc_refresh: Duration,
    pub initial_size: (u16, u16),
    /// How long a pty send waits for the input prompt to appear.
    pub prompt_wait: Duration,
    /// Replay keyframe interval per live run (§5.3); zero turns keyframes off.
    pub keyframe_every: Duration,
}

impl std::fmt::Debug for SupervisorOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SupervisorOptions")
            .field("runs_dir", &self.runs_dir)
            .field("grace", &self.grace)
            .finish_non_exhaustive()
    }
}

impl std::fmt::Debug for StopOptions<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StopOptions")
            .field("force", &self.force)
            .field("exit_actions", &self.exit_actions)
            .finish_non_exhaustive()
    }
}

impl SupervisorOptions {
    #[must_use]
    pub fn new(runs_dir: PathBuf, hooks: Arc<dyn SupervisorHooks>, clock: Clock) -> Self {
        Self {
            runs_dir,
            hooks,
            backend: Arc::new(MuxBackend),
            trust: Arc::new(NoTrustGate),
            clock,
            grace: Duration::from_secs(5),
            proc_refresh: Duration::from_secs(30),
            initial_size: (120, 40),
            prompt_wait: Duration::from_millis(1500),
            keyframe_every: Duration::from_millis(keyframes::DEFAULT_KEYFRAME_EVERY_MS),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartResult {
    Started {
        pid: i32,
        pid_start: String,
    },
    /// The plan's precondition failed: Claude would stop at its trust dialog for `path`.
    WorkspaceTrust {
        path: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeliverResult {
    Delivered,
    NotAtPrompt,
    Failed,
}

#[derive(Default)]
pub struct StopOptions<'a> {
    pub force: bool,
    /// The adapter's graceful exit (`/exit`), tried before signals.
    pub exit_actions: Vec<SendAction>,
    pub at_prompt: Option<&'a (dyn Fn(&ScreenProbe) -> bool + Sync)>,
}

enum Io {
    Pty(Box<dyn PtyProcess>),
    Pipes(tokio::sync::Mutex<Option<tokio::process::ChildStdin>>),
}

/// Screen and attached clients under one lock: output is applied and fanned out while holding it,
/// so a snapshot plus the sink installed with it miss nothing and repeat nothing.
struct View {
    screen: Box<dyn Screen>,
    /// Each attached client and the size it asked for.
    sinks: HashMap<u64, SinkEntry>,
}

impl View {
    fn new(screen: Box<dyn Screen>) -> Self {
        Self {
            screen,
            sinks: HashMap::new(),
        }
    }
}

type SinkEntry = (Arc<dyn TerminalSink>, Option<(u16, u16)>);

struct Managed {
    run_id: String,
    session_ref: String,
    pid: i32,
    io: Io,
    view: Mutex<View>,
    stopping: AtomicBool,
    last_look: last_look::LastLook,
    taken_over: AtomicBool,
    /// The person's keys reach this pty without a take-over: Captain's own terminal, where a
    /// take-over would hold every agent message while the cursor sits in its pane.
    direct: AtomicBool,
    /// When the person last typed into a line not yet sent (no Enter since): deliveries wait.
    half_line: Mutex<Option<std::time::Instant>>,
    /// The person's keys during a take-over, rebuilt into the lines they submit.
    typed: Mutex<typed_lines::LineBuffer>,
    exited: watch::Sender<Option<Exit>>,
    finished: watch::Sender<Option<ExitInfo>>,
    last_record: Mutex<Option<ProcRecord>>,
    /// proc.json writes, one at a time, never after the run ended (#182).
    record_write: tokio::sync::Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// In a terminal run's log where the daemon began to stop it: what follows is Claude's own exit
/// (`/exit`, "Background work is running", "Resume this session with…"), which a replay leaves out
/// (12/22). An OSC no terminal knows, so it draws nothing. The desktop's replay reads both marks.
const STOP_MARK: &[u8] = b"\x1b]7502;captain-stop\x07";
/// Where a later process of the same run goes on, so an earlier stop no longer ends the replay.
const START_MARK: &[u8] = b"\x1b]7502;captain-start\x07";

/// Where a run's keyframes go and how far its log reaches.
struct Keyframes {
    dir: PathBuf,
    offset: u64,
    last: u64,
    /// [`STOP_MARK`] is written: the screen from here on is the program's exit.
    stopped: bool,
}

struct State {
    runs: HashMap<String, Arc<Managed>>,
    /// sessionRef → run: one live process per session, the only lock Claude has (spike §4).
    sessions: HashMap<String, String>,
    /// The daemon is stopping: no process may start any more.
    closed: bool,
}

pub struct Supervisor {
    opts: SupervisorOptions,
    state: Mutex<State>,
    next_sink: AtomicU64,
    /// Ending what finished runs left running.
    cleanups: TaskTracker,
}

impl std::fmt::Debug for Supervisor {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Supervisor")
            .field("runs", &self.active())
            .finish_non_exhaustive()
    }
}

fn internal(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, msg)
}

fn io_err(what: &str, path: &Path, e: &std::io::Error) -> CaptainError {
    internal(format!("{what} {}: {e}", path.display()))
}

impl Supervisor {
    #[must_use]
    pub fn new(opts: SupervisorOptions) -> Arc<Self> {
        Arc::new(Self {
            opts,
            state: Mutex::new(State {
                runs: HashMap::new(),
                sessions: HashMap::new(),
                closed: false,
            }),
            next_sink: AtomicU64::new(1),
            cleanups: TaskTracker::new(),
        })
    }

    #[must_use]
    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.opts.runs_dir.join(run_id)
    }

    fn get(&self, run_id: &str) -> Option<Arc<Managed>> {
        lock(&self.state).runs.get(run_id).cloned()
    }

    #[must_use]
    pub fn has(&self, run_id: &str) -> bool {
        lock(&self.state).runs.contains_key(run_id)
    }

    #[must_use]
    pub fn active(&self) -> Vec<String> {
        lock(&self.state).runs.keys().cloned().collect()
    }

    #[must_use]
    pub fn probe(&self, run_id: &str) -> Option<ScreenProbe> {
        self.get(run_id).map(|m| lock(&m.view).screen.probe())
    }

    /// The last `lines` lines and the screen size.
    #[must_use]
    pub fn text(&self, run_id: &str, lines: usize) -> Option<(String, u16, u16)> {
        self.get(run_id).map(|m| {
            let v = lock(&m.view);
            let (c, r) = v.screen.size();
            (v.screen.text(lines), c, r)
        })
    }

    /// Deliver one `SendAction`. pty bytes go in only when `at_prompt` says the screen is an empty
    /// input prompt: a keystroke in a permission or trust dialog can approve something (§6.2).
    pub async fn deliver(
        &self,
        run_id: &str,
        action: &SendAction,
        at_prompt: &(dyn Fn(&ScreenProbe) -> bool + Sync),
    ) -> DeliverResult {
        let Some(m) = self.get(run_id) else {
            return DeliverResult::Failed;
        };
        wait_for_line(&m).await;
        match action {
            SendAction::Socket { path, frame } => {
                match inbox::deliver_to_inbox(Path::new(path), frame, Duration::from_secs(2)).await
                {
                    Ok(()) => DeliverResult::Delivered,
                    Err(e) => {
                        tracing::warn!(run_id, error = %e, "inbox delivery failed");
                        DeliverResult::Failed
                    }
                }
            }
            SendAction::Stdin { line } => {
                let Io::Pipes(stdin) = &m.io else {
                    return DeliverResult::Failed;
                };
                let mut guard = stdin.lock().await;
                let Some(w) = guard.as_mut() else {
                    return DeliverResult::Failed;
                };
                let Ok(mut b) = serde_json::to_vec(line) else {
                    return DeliverResult::Failed;
                };
                b.push(b'\n');
                if w.write_all(&b).await.is_ok() {
                    DeliverResult::Delivered
                } else {
                    DeliverResult::Failed
                }
            }
            SendAction::Pty { bytes, .. } => {
                let Io::Pty(p) = &m.io else {
                    return DeliverResult::Failed;
                };
                // The Stop hook can land before the TUI has redrawn its prompt, so a send right
                // after a turn ends waits briefly for the prompt instead of giving up at once.
                if !self
                    .wait_for_prompt(run_id, at_prompt, self.opts.prompt_wait)
                    .await
                {
                    return DeliverResult::NotAtPrompt;
                }
                if p.write(bytes.as_bytes()).is_ok() {
                    DeliverResult::Delivered
                } else {
                    DeliverResult::Failed
                }
            }
        }
    }

    /// True once the run's screen shows an empty input prompt, false at `within` or when the run
    /// is gone.
    pub async fn wait_for_prompt(
        &self,
        run_id: &str,
        at_prompt: &(dyn Fn(&ScreenProbe) -> bool + Sync),
        within: Duration,
    ) -> bool {
        let Some(m) = self.get(run_id) else {
            return false;
        };
        let deadline = tokio::time::Instant::now() + within;
        loop {
            let probe = lock(&m.view).screen.probe();
            if at_prompt(&probe) {
                return true;
            }
            let gone = !self.get(run_id).is_some_and(|x| Arc::ptr_eq(&x, &m));
            if tokio::time::Instant::now() >= deadline || gone {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }

    /// Captain in its terminal: the person types into it directly (no take-over).
    pub fn set_direct_input(&self, run_id: &str, on: bool) {
        if let Some(m) = self.get(run_id) {
            m.direct.store(on, Ordering::SeqCst);
        }
    }

    pub fn set_taken_over(&self, run_id: &str, on: bool) {
        if let Some(m) = self.get(run_id) {
            *lock(&m.typed) = typed_lines::LineBuffer::default();
            m.taken_over.store(on, Ordering::SeqCst);
        }
    }

    /// Applied as is (not one client's size).
    pub fn resize(&self, run_id: &str, cols: u16, rows: u16) {
        if let Some(m) = self.get(run_id) {
            apply_size(&m, Some((cols, rows)));
        }
    }

    /// Graceful exit actions first (adapter exit), then SIGTERM to the group, then SIGKILL, then
    /// every recorded descendant (§6.2). Resolves when the process has exited and was cleaned up.
    pub async fn stop(&self, run_id: &str, opts: StopOptions<'_>) -> Option<ExitInfo> {
        let m = self.get(run_id)?;
        m.stopping.store(true, Ordering::SeqCst);
        // Children that left the group are only found through the record: take a fresh one.
        self.refresh_record(&m).await;
        let grace = self.opts.grace;
        let mut exited = m.exited.subscribe();
        let wait_exit = |exited: &mut watch::Receiver<Option<Exit>>| {
            let mut rx = exited.clone();
            async move {
                tokio::time::timeout(grace, rx.wait_for(Option::is_some))
                    .await
                    .is_ok()
            }
        };
        if !opts.force {
            let never = |_: &ScreenProbe| false;
            let at_prompt = opts.at_prompt.unwrap_or(&never);
            if !opts.exit_actions.is_empty() {
                last_look::draw_all(&m).await;
            }
            m.last_look.end();
            for action in &opts.exit_actions {
                self.deliver(run_id, action, at_prompt).await;
            }
            let pipes = if let Io::Pipes(stdin) = &m.io {
                // EOF on stdin ends a headless run's session.
                stdin.lock().await.take();
                true
            } else {
                false
            };
            if !opts.exit_actions.is_empty() || pipes {
                wait_exit(&mut exited).await;
            }
        }
        m.last_look.end();
        if m.exited.borrow().is_none() {
            self.refresh_record(&m).await;
            signal_group(m.pid, Signal::SIGTERM);
            if !wait_exit(&mut exited).await {
                signal_group(m.pid, Signal::SIGKILL);
            }
        }
        let mut finished = m.finished.subscribe();
        finished
            .wait_for(Option::is_some)
            .await
            .ok()
            .and_then(|f| *f)
    }

    /// From here on no process starts. What runs now is in [`Self::active`], and nothing joins it.
    pub fn close(&self) {
        lock(&self.state).closed = true;
    }

    /// Daemon shutdown: every run goes, and none starts after it.
    pub async fn stop_all(&self) {
        self.close();
        let ids = self.active();
        let stops = ids.iter().map(|id| {
            self.stop(
                id,
                StopOptions {
                    force: true,
                    ..StopOptions::default()
                },
            )
        });
        futures_util::future::join_all(stops).await;
        self.cleanups.close();
        self.cleanups.wait().await;
    }
}

/// The pty takes the smallest size among attached clients (tmux's default), or `exact`.
fn apply_size(m: &Managed, exact: Option<(u16, u16)>) {
    let mut v = lock(&m.view);
    apply_size_locked(m, &mut v, exact);
}

fn apply_size_locked(m: &Managed, v: &mut View, exact: Option<(u16, u16)>) {
    // Nobody sees it any more, and a new size would spoil what the replay keeps.
    if m.stopping.load(Ordering::SeqCst) {
        return;
    }
    let want = exact.or_else(|| {
        v.sinks
            .values()
            .filter_map(|(_, s)| *s)
            .reduce(|a, b| (a.0.min(b.0), a.1.min(b.1)))
    });
    let Some((cols, rows)) = want else { return };
    // Binary resize frames carry any u16; a screen allocates cols x rows cells.
    let (cols, rows) = (
        cols.clamp(1, MAX_TERMINAL_SIZE),
        rows.clamp(1, MAX_TERMINAL_SIZE),
    );
    if v.screen.size() == (cols, rows) {
        return;
    }
    v.screen.resize(cols, rows);
    if let Io::Pty(p) = &m.io {
        p.resize(cols, rows);
    }
}

impl TerminalHost for Supervisor {
    fn attach(
        &self,
        run_id: &str,
        cols: u16,
        rows: u16,
        sink: Box<dyn TerminalSink>,
    ) -> Option<Attached> {
        let m = self.get(run_id)?;
        let id = self.next_sink.fetch_add(1, Ordering::SeqCst);
        // The screen takes the new client's size before the snapshot: a snapshot taller than the
        // client's terminal scrolls its top rows away there. One lock, so no output slips in
        // between the snapshot and the sink.
        let snapshot = {
            let mut v = lock(&m.view);
            let size = (cols > 0 && rows > 0).then_some((cols, rows));
            v.sinks.insert(id, (Arc::new(SinkArc(sink)), size));
            if size.is_some() {
                apply_size_locked(&m, &mut v, None);
            }
            let (c, r) = v.screen.size();
            encode_snapshot(&v.screen.snapshot_ansi(true), c, r)
        };
        let client = Client {
            m,
            id,
            hooks: Arc::clone(&self.opts.hooks),
        };
        Some(Attached {
            snapshot,
            pending: Vec::new(),
            client: Box::new(client),
        })
    }
}
