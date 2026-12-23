//! The only code in the daemon that touches agent processes (TECH_DESIGN §4.4). Owns the pty (or pipes), the headless screen,
//! the raw log and the process-tree record. Knows nothing about tasks or the DB.

pub mod backend;
pub mod inbox;
pub mod keyframes;
mod last_look;
pub mod left_behind;
pub mod output;
pub mod proc_tree;
pub mod trust;
pub mod typed_lines;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use captain_adapters::{LaunchKind, LaunchPlan, ScreenProbe, SendAction};
use captain_protocol::{CaptainError, ErrorCode};
use nix::sys::signal::Signal;
use serde_json::Value;
use tokio::io::{AsyncBufReadExt as _, AsyncReadExt as _, AsyncWriteExt as _};
use tokio::sync::watch;
use tokio_util::task::TaskTracker;

use crate::clock::Clock;
use crate::domains::proc::{cannot_start, spawnable};
use crate::run_control::stopping;
use crate::terminal::{Attached, TerminalClient, TerminalHost, TerminalSink, encode_snapshot};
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
    /// The person submitted a line in a taken-over terminal (#343, #344).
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

    pub async fn start(
        self: &Arc<Self>,
        run_id: &str,
        plan: &LaunchPlan,
    ) -> Result<StartResult, CaptainError> {
        {
            let st = lock(&self.state);
            if st.closed {
                return Err(stopping());
            }
            if st.runs.contains_key(run_id) {
                return Err(internal(format!("run {run_id} already has a process")));
            }
            if let Some(holder) = st.sessions.get(&plan.session_ref) {
                return Err(internal(format!(
                    "session {} is held by live run {holder}; one process per session",
                    plan.session_ref
                )));
            }
        }
        for pre in &plan.preconditions {
            let captain_adapters::Precondition::WorkspaceTrust { path } = pre;
            // Only a definite "untrusted" blocks; "unknown" spawns and the screen probe catches it.
            if self.opts.trust.blocked(path).await {
                return Ok(StartResult::WorkspaceTrust { path: path.clone() });
            }
        }

        let dir = self.run_dir(run_id);
        prepare_files(&dir, plan)?;
        let log_path = dir.join("output.log");
        let (cols, rows) = self.opts.initial_size;
        let screen = self.opts.backend.screen(cols, rows, DEFAULT_SCROLLBACK);
        let (out_tx, out_rx) = output::queue();
        let (exited, _) = watch::channel(None);
        let (finished, _) = watch::channel(None);

        let (io, pid) = match plan.kind {
            LaunchKind::Pty => self.spawn_pty(plan, cols, rows, &out_tx)?,
            LaunchKind::Headless => self.spawn_headless(run_id, plan, &out_tx, &exited).await?,
        };
        drop(out_tx);

        let m = Arc::new(Managed {
            run_id: run_id.to_owned(),
            session_ref: plan.session_ref.clone(),
            pid,
            io,
            view: Mutex::new(View::new(screen)),
            stopping: AtomicBool::new(false),
            last_look: last_look::LastLook::default(),
            taken_over: AtomicBool::new(false),
            direct: AtomicBool::new(false),
            half_line: Mutex::new(None),
            typed: Mutex::new(typed_lines::LineBuffer::default()),
            exited,
            finished,
            last_record: Mutex::new(None),
            record_write: tokio::sync::Mutex::new(()),
        });
        let closed = {
            let mut st = lock(&self.state);
            if !st.closed {
                st.runs.insert(run_id.to_owned(), Arc::clone(&m));
                st.sessions
                    .insert(plan.session_ref.clone(), run_id.to_owned());
            }
            st.closed
        };
        if closed {
            // Spawned while the stop began, after it had listed what to end. Left alive, the
            // daemon would wait for it for good (exploratory test D15, 12/22).
            signal_group(pid, Signal::SIGKILL);
            return Err(stopping());
        }
        if let Io::Pty(_) = &m.io {
            let waiter = Arc::clone(&m);
            tokio::task::spawn_blocking(move || {
                if let Io::Pty(p) = &waiter.io {
                    let exit = p.wait();
                    waiter.exited.send_replace(Some(exit));
                }
            });
        }
        // Keyframe offsets count what an earlier process of this run left in the log.
        let base = tokio::fs::metadata(&log_path).await.map_or(0, |m| m.len());
        let log = tokio::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .mode(0o600)
            .open(&log_path)
            .await
            .map_err(|e| io_err("open", &log_path, &e))?;
        let kf = Keyframes {
            dir: keyframes::keyframe_dir_of(&log_path),
            offset: base,
            last: base,
            stopped: false,
        };
        tokio::spawn(Arc::clone(self).pump(Arc::clone(&m), out_rx, log, kf));
        tokio::spawn(Arc::clone(self).refresh_loop(Arc::clone(&m)));

        // The start time is what tells this process apart from a later one with the same pid.
        let pid_start = tokio::task::spawn_blocking(list_processes)
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|rows| rows.into_iter().find(|r| r.pid == pid))
            .map_or_else(|| "unknown".to_owned(), |r| r.start);
        Ok(StartResult::Started { pid, pid_start })
    }

    fn spawn_pty(
        &self,
        plan: &LaunchPlan,
        cols: u16,
        rows: u16,
        out: &output::OutTx,
    ) -> Result<(Io, i32), CaptainError> {
        let mut argv = vec![plan.file.clone()];
        argv.extend(spawnable(&plan.args));
        let pty = self
            .opts
            .backend
            .spawn_pty(&PtySpec {
                argv,
                cwd: PathBuf::from(&plan.cwd),
                env: plan.env.clone(),
                cols,
                rows,
            })
            .map_err(|e| cannot_start(&plan.file, Path::new(&plan.cwd), &e))?;
        let pid = pty.pid();
        if let Some(mut reader) = pty.take_reader() {
            let tx = out.clone();
            tokio::task::spawn_blocking(move || {
                let mut buf = vec![0u8; 64 * 1024];
                loop {
                    match std::io::Read::read(&mut reader, &mut buf) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            // Blocks while the pump is behind: the pty then holds the program.
                            let chunk = buf.get(..n).unwrap_or_default().to_vec();
                            if tx.blocking_send(chunk).is_err() {
                                break;
                            }
                        }
                    }
                }
            });
        }
        Ok((Io::Pty(pty), pid))
    }

    async fn spawn_headless(
        &self,
        run_id: &str,
        plan: &LaunchPlan,
        out: &output::OutTx,
        exited: &watch::Sender<Option<Exit>>,
    ) -> Result<(Io, i32), CaptainError> {
        let mut child = tokio::process::Command::new(&plan.file)
            .args(spawnable(&plan.args))
            .current_dir(&plan.cwd)
            .env_clear()
            .envs(&plan.env)
            // Its own group, so stopping it reaches everything it started.
            .process_group(0)
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .kill_on_drop(false)
            .spawn()
            .map_err(|e| cannot_start(&plan.file, Path::new(&plan.cwd), &e))?;
        let pid = child
            .id()
            .and_then(|p| i32::try_from(p).ok())
            .ok_or_else(|| internal("spawned child has no pid"))?;
        let mut stdin = child.stdin.take();
        if let (Some(lines), Some(w)) = (&plan.stdin_lines, stdin.as_mut()) {
            for line in lines {
                let mut b = serde_json::to_vec(line).map_err(|e| internal(e.to_string()))?;
                b.push(b'\n');
                let _ = w.write_all(&b).await;
            }
        }
        let stdout = child.stdout.take();
        let stderr = child.stderr.take();
        let hooks = Arc::clone(&self.opts.hooks);
        let id = run_id.to_owned();
        let tx = out.clone();
        let stdout_done = tokio::spawn(async move {
            let Some(stdout) = stdout else { return };
            let mut lines = tokio::io::BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                let _ = tx.send(format!("{line}\r\n").into_bytes()).await;
                if line.trim().is_empty() {
                    continue;
                }
                // Not JSON: it is already in the log.
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    hooks.stream_line(&id, v);
                }
            }
        });
        let tx = out.clone();
        let stderr_done = tokio::spawn(async move {
            let Some(mut stderr) = stderr else { return };
            let mut buf = vec![0u8; 16 * 1024];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                let text =
                    String::from_utf8_lossy(buf.get(..n).unwrap_or_default()).replace('\n', "\r\n");
                let _ = tx.send(text.into_bytes()).await;
            }
        });
        let exited = exited.clone();
        tokio::spawn(async move {
            let status = child.wait().await;
            // Output first: the run's last words must be in the log before it counts as ended.
            let _ = stdout_done.await;
            let _ = stderr_done.await;
            let exit = match status {
                Ok(s) => {
                    use std::os::unix::process::ExitStatusExt as _;
                    Exit {
                        code: s.code(),
                        signal: s.signal(),
                    }
                }
                Err(_) => Exit {
                    code: None,
                    signal: None,
                },
            };
            exited.send_replace(Some(exit));
        });
        Ok((Io::Pipes(tokio::sync::Mutex::new(stdin)), pid))
    }

    /// Output → log, screen, attached clients, keyframes; then, once the process is gone and its
    /// output drained, cleanup and the `exited` hook.
    async fn pump(
        self: Arc<Self>,
        m: Arc<Managed>,
        mut out: output::OutRx,
        mut log: tokio::fs::File,
        mut kf: Keyframes,
    ) {
        let mut exited = m.exited.subscribe();
        let mut out_open = true;
        if kf.offset > 0 && matches!(m.io, Io::Pty(_)) {
            let _ = log.write_all(START_MARK).await;
            kf.offset += START_MARK.len() as u64;
        }
        let every = self.opts.keyframe_every;
        let mut tick = tokio::time::interval(if every.is_zero() {
            Duration::from_secs(3600)
        } else {
            every
        });
        tick.reset();
        loop {
            tokio::select! {
                chunk = out.recv(), if out_open => match chunk {
                    Some(first) => {
                        let bytes = output::batch(first, &mut out);
                        if m.last_look.over()
                            && !kf.stopped
                            && matches!(m.io, Io::Pty(_))
                        {
                            // The screen as the person last saw it, then the mark.
                            self.keyframe(&m, &mut kf).await;
                            kf.stopped = true;
                            let _ = log.write_all(STOP_MARK).await;
                            kf.offset += STOP_MARK.len() as u64;
                        }
                        let _ = log.write_all(&bytes).await;
                        kf.offset += bytes.len() as u64;
                        m.last_look.wrote(bytes.len());
                        let (replies, status) = {
                            let mut v = lock(&m.view);
                            let replies = v.screen.write(&bytes);
                            // A run being stopped is let go in front of the person: its own exit
                            // dialog and "Resume this session with…" only flashed by (12/22).
                            if !m.stopping.load(Ordering::SeqCst) {
                                for (sink, _) in v.sinks.values() {
                                    sink.output(&bytes);
                                }
                            }
                            (replies, v.screen.take_status())
                        };
                        if !replies.is_empty()
                            && let Io::Pty(p) = &m.io
                        {
                            let _ = p.write(&replies);
                        }
                        self.opts.hooks.screen_changed(&m.run_id);
                        for s in status {
                            self.opts.hooks.program_status(&m.run_id, s);
                        }
                    }
                    None => out_open = false,
                },
                _ = tick.tick(), if !every.is_zero() => {
                    self.keyframe(&m, &mut kf).await;
                }
                () = async { let _ = exited.wait_for(Option::is_some).await; }, if !out_open => break,
            }
        }
        if !every.is_zero() {
            // One last keyframe so the end of a finished run seeks at once.
            self.keyframe(&m, &mut kf).await;
        }
        let exit = m.exited.borrow().unwrap_or(Exit {
            code: None,
            signal: None,
        });
        self.finish(&m, exit, &mut log).await;
    }

    /// Only when output arrived since the last one and the screen is not mid escape sequence; a
    /// failure is logged and skipped, keyframes only speed replay up.
    async fn keyframe(&self, m: &Managed, kf: &mut Keyframes) {
        let look = m.last_look.rows().filter(|_| !kf.stopped);
        if kf.offset <= kf.last && look.is_none() {
            return;
        }
        let shot = {
            let v = lock(&m.view);
            if !v.screen.at_ground() {
                return;
            }
            let (cols, rows) = v.screen.size();
            let whole = look.and_then(|rows| Some((v.screen.conversation_ansi()?, rows)));
            let (data, rows) = whole.unwrap_or_else(|| (v.screen.snapshot_ansi(true), rows));
            keyframes::ScreenAtOffset {
                data,
                offset: kf.offset,
                cols,
                rows,
            }
        };
        kf.last = kf.offset;
        let dir = kf.dir.clone();
        let taken_at = self.opts.clock.now_iso();
        let written =
            tokio::task::spawn_blocking(move || keyframes::write_keyframe(&dir, &shot, &taken_at))
                .await;
        if !matches!(written, Ok(Ok(_))) {
            tracing::warn!(run_id = m.run_id, "keyframe write failed");
        }
    }

    async fn finish(&self, m: &Arc<Managed>, exit: Exit, log: &mut tokio::fs::File) {
        let info = ExitInfo {
            exit_code: exit.code,
            signal: exit.signal,
            stopped_by_us: m.stopping.load(Ordering::SeqCst),
        };
        // Leftover children of a finished agent (dev servers, watchers) are leaks (§7.3).
        signal_group(m.pid, Signal::SIGTERM);
        let leftovers: Vec<_> = lock(&m.last_record)
            .as_ref()
            .map(|r| r.tree.iter().filter(|p| p.pid != m.pid).cloned().collect())
            .unwrap_or_default();
        let (id, runs, grace) = (
            m.run_id.clone(),
            self.opts.runs_dir.clone(),
            self.opts.grace,
        );
        let record = self.run_dir(&m.run_id).join("proc.json");
        self.cleanups.spawn(async move {
            let home = runs.parent().unwrap_or(&runs);
            left_behind::end(&id, home, &leftovers, grace).await;
            // Kept until then: a daemon killed meanwhile leaves the rest to the next one.
            let _ = tokio::fs::remove_file(record).await;
        });
        let _ = log.flush().await;
        {
            let mut st = lock(&self.state);
            st.runs.remove(&m.run_id);
            st.sessions.remove(&m.session_ref);
        }
        let sinks: Vec<_> = lock(&m.view).sinks.drain().map(|(_, (s, _))| s).collect();
        for s in sinks {
            s.ended(info.exit_code, info.stopped_by_us);
        }
        self.opts.hooks.exited(&m.run_id, info);
        m.finished.send_replace(Some(info));
    }

    async fn refresh_loop(self: Arc<Self>, m: Arc<Managed>) {
        let mut finished = m.finished.subscribe();
        loop {
            self.refresh_record(&m).await;
            tokio::select! {
                () = tokio::time::sleep(self.opts.proc_refresh) => {}
                _ = finished.wait_for(Option::is_some) => return,
            }
        }
    }

    async fn refresh_record(&self, m: &Arc<Managed>) {
        let _w = m.record_write.lock().await;
        if m.finished.borrow().is_some() {
            return;
        }
        let Ok(Ok(rows)) = tokio::task::spawn_blocking(list_processes).await else {
            tracing::warn!(run_id = m.run_id, "proc record refresh failed");
            return;
        };
        let tree = collect_tree(&rows, m.pid, m.pid);
        let Some(root) = tree.iter().find(|p| p.pid == m.pid) else {
            return;
        };
        let rec = ProcRecord {
            run_id: m.run_id.clone(),
            root: root.as_ref(),
            pgid: m.pid,
            tree: tree.iter().map(proc_tree::ProcRow::as_ref).collect(),
            updated_at: self.opts.clock.now_iso(),
        };
        let path = self.run_dir(&m.run_id).join("proc.json");
        if let Err(e) = proc_tree::write_proc_record(&path, &rec) {
            tracing::warn!(run_id = m.run_id, error = %e, "proc record write failed");
        }
        *lock(&m.last_record) = Some(rec);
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

fn prepare_files(dir: &Path, plan: &LaunchPlan) -> Result<(), CaptainError> {
    use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
    let mkdir = |d: &Path| {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(d)
            .map_err(|e| io_err("mkdir", d, &e))
    };
    mkdir(dir)?;
    // Made by someone else with looser rights, Claude would refuse its inbox there and exit.
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))
        .map_err(|e| io_err("chmod", dir, &e))?;
    for f in &plan.setup_files {
        let p = Path::new(&f.path);
        if let Some(parent) = p.parent() {
            mkdir(parent)?;
        }
        std::fs::write(p, &f.content).map_err(|e| io_err("write", p, &e))?;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(f.mode.unwrap_or(0o600)))
            .map_err(|e| io_err("chmod", p, &e))?;
    }
    if let Some(inbox) = &plan.inbox_path {
        let _ = std::fs::remove_file(inbox);
    }
    Ok(())
}

struct Client {
    m: Arc<Managed>,
    id: u64,
    hooks: Arc<dyn SupervisorHooks>,
}

/// A message for a terminal the person types into waits while they have a line half typed, so
/// it lands after their Enter rather than inside their words. Keys idle this long count as
/// abandoned; and it never waits longer than `HALF_LINE_MAX` in all.
const HALF_LINE_IDLE: Duration = Duration::from_secs(5);
const HALF_LINE_MAX: Duration = Duration::from_secs(120);

async fn wait_for_line(m: &Managed) {
    if !m.direct.load(Ordering::SeqCst) {
        return;
    }
    let start = std::time::Instant::now();
    while start.elapsed() < HALF_LINE_MAX {
        let busy = lock(&m.half_line).is_some_and(|t| t.elapsed() < HALF_LINE_IDLE);
        if !busy {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Whether, after `bytes`, the person has words on the line not yet sent: text after the last
/// Enter. Escape sequences alone (focus reports, arrows) leave it as it was.
fn half_line_after(bytes: &[u8], before: bool) -> bool {
    if bytes.first() == Some(&0x1b) {
        return before;
    }
    match bytes.iter().rposition(|b| *b == b'\r' || *b == b'\n') {
        Some(at) => at + 1 < bytes.len(),
        None => before || !bytes.is_empty(),
    }
}

impl TerminalClient for Client {
    fn input(&self, bytes: &[u8]) {
        let direct = self.m.direct.load(Ordering::SeqCst);
        if (direct || self.m.taken_over.load(Ordering::SeqCst))
            && let Io::Pty(p) = &self.m.io
        {
            if direct {
                let mut h = lock(&self.m.half_line);
                *h = half_line_after(bytes, h.is_some()).then(std::time::Instant::now);
            } else {
                // Captain's own terminal is its chat; only a take-over's lines go on a task.
                let lines = lock(&self.m.typed).feed(bytes);
                for line in lines {
                    self.hooks.typed(&self.m.run_id, line);
                }
            }
            let _ = p.write(bytes);
        }
    }

    fn resize(&self, cols: u16, rows: u16) {
        if let Some(entry) = lock(&self.m.view).sinks.get_mut(&self.id) {
            entry.1 = Some((cols, rows));
        }
        apply_size(&self.m, None);
    }

    fn resync(&self, emit: &mut dyn FnMut(&str, u16, u16)) {
        let v = lock(&self.m.view);
        let (cols, rows) = v.screen.size();
        emit(&v.screen.snapshot_ansi(true), cols, rows);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // The smallest client left: the others get their room back.
        let had_size = lock(&self.m.view)
            .sinks
            .remove(&self.id)
            .is_some_and(|(_, s)| s.is_some());
        if had_size {
            apply_size(&self.m, None);
        }
    }
}

struct SinkArc(Box<dyn TerminalSink>);

impl TerminalSink for SinkArc {
    fn output(&self, bytes: &[u8]) {
        self.0.output(bytes);
    }
    fn ended(&self, exit_code: Option<i32>, stopped_by_us: bool) {
        self.0.ended(exit_code, stopped_by_us);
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

#[cfg(test)]
mod line_tests {
    use super::half_line_after;

    #[test]
    fn a_half_typed_line_is_words_after_the_last_enter() {
        assert!(half_line_after(b"hel", false));
        assert!(!half_line_after(b"lo\r", true));
        assert!(half_line_after(b"\rnext", false));
        assert!(
            half_line_after(b"\x1b[O", true),
            "a focus report changes nothing"
        );
        assert!(!half_line_after(b"\x1b[I", false));
    }
}
