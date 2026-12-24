//! Assembly and lifecycle: register every domain, take the socket (the single-instance lock),
//! serve, start the domains, and on shutdown drain in reverse order (TECH_DESIGN §7.2).

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};

use crate::clock::Clock;
use crate::config::DaemonConfig;
use crate::dispatch::Dispatcher;
use crate::domain::{Domain, Registry};
use crate::domains::connectors::{Connectors, role_of};
use crate::domains::runs::{RunsDomain, RunsOptions};
use crate::domains::sources::WatchDomains;
use crate::domains::system::{AgentLimits, System};
use crate::domains::wiring::TaskDomains;
use crate::runtime::{Phase, Runtime};
use crate::server::home_lock::{self, Taken};
use crate::server::socket::{Acquired, acquire_socket, still_owner};
use crate::server::{ConnectionOptions, serve_connection};
use crate::store::Store;
use crate::web::{Web, WebDeps, listen};
use captain_core::OpenOptions;

/// How often the daemon checks that its socket file was not replaced by another daemon.
const OWNER_CHECK: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// Served until shut down.
    Stopped,
    /// Another daemon owns the socket; nothing was started.
    AnotherDaemon,
}

pub struct Daemon {
    rt: Arc<Runtime>,
    domains: Vec<Arc<dyn Domain>>,
    web: Arc<Web>,
    /// Domains whose `start` is skipped in safe mode (their methods still answer).
    background: Vec<bool>,
    safe_mode: bool,
    /// Where the person is told that the web port could not be opened.
    store: Option<Arc<Store>>,
}

/// The control socket, bound and owned: the single-instance lock. Bind before opening the
/// database, so a second daemon never migrates it or bumps its epoch.
#[derive(Debug)]
pub struct Bound {
    listener: tokio::net::UnixListener,
    inode: u64,
}

impl std::fmt::Debug for Daemon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Daemon")
            .field(
                "domains",
                &self.domains.iter().map(|d| d.name()).collect::<Vec<_>>(),
            )
            .finish_non_exhaustive()
    }
}

impl Daemon {
    /// A daemon with the runtime's own `system` domain.
    #[must_use]
    pub fn new(rt: Arc<Runtime>) -> Self {
        let web = Arc::new(Web::new(&rt));
        let mut d = Self {
            rt,
            domains: Vec::new(),
            web: Arc::clone(&web),
            background: Vec::new(),
            safe_mode: false,
            store: None,
        };
        d.add(Arc::new(System {
            limits: crate::domains::system::AgentLimits::default(),
        }));
        d.add(web);
        d.add(Arc::new(crate::tokens::Tokens));
        d
    }

    #[must_use]
    pub fn runtime(&self) -> &Arc<Runtime> {
        &self.rt
    }

    /// Domains start in the order added and stop in reverse.
    pub fn add(&mut self, domain: Arc<dyn Domain>) -> &mut Self {
        self.domains.push(domain);
        self.background.push(false);
        self
    }

    /// A domain whose background work (scheduling, watching, handovers) must not start in safe
    /// mode (§7.5); its methods answer either way.
    pub fn add_background(&mut self, domain: Arc<dyn Domain>) -> &mut Self {
        self.domains.push(domain);
        self.background.push(true);
        self
    }

    /// After a crash loop: nothing resumed or scheduled until a clean restart.
    pub fn set_safe_mode(&mut self, on: bool) -> &mut Self {
        self.safe_mode = on;
        self
    }

    /// The store for the daemon's own Needs-you cards.
    pub fn set_store(&mut self, store: Arc<Store>) -> &mut Self {
        self.store = Some(store);
        self
    }

    /// Take the socket; `None` when another daemon owns it.
    pub async fn bind(rt: &Runtime) -> Result<Option<Bound>, CaptainError> {
        Ok(match acquire_socket(&rt.config.socket_path).await? {
            Acquired::Bound { listener, inode } => Some(Bound { listener, inode }),
            Acquired::AnotherDaemon => None,
        })
    }

    /// Every domain's handlers in one table; a duplicate or unknown method is an error.
    pub fn registry(&self) -> Result<Registry, CaptainError> {
        let mut reg = Registry::default();
        for d in &self.domains {
            reg.begin(d.name());
            Arc::clone(d).register(&mut reg)?;
        }
        Ok(reg)
    }

    /// Bind, then serve until `rt.shutdown` is cancelled.
    pub async fn serve(self) -> Result<Outcome, CaptainError> {
        match Self::bind(&self.rt).await? {
            Some(bound) => self.serve_on(bound).await,
            None => Ok(Outcome::AnotherDaemon),
        }
    }

    /// Serve on a socket from [`Daemon::bind`] until `rt.shutdown` is cancelled.
    pub async fn serve_on(self, bound: Bound) -> Result<Outcome, CaptainError> {
        let Bound {
            mut listener,
            mut inode,
        } = bound;
        let mut registry = self.registry()?;
        let http = registry.take_http();
        let registry = Arc::new(registry);
        let rt = Arc::clone(&self.rt);
        let path = rt.config.socket_path.clone();
        tracing::info!(socket = %path.display(), missing = registry.missing().len(), "serving");
        let dispatcher = Dispatcher::new(Arc::clone(&rt), registry);
        let web_dispatcher = dispatcher.clone();

        let accept_rt = Arc::clone(&rt);
        let accept_path = path.clone();
        let accept = tokio::spawn(async move {
            let mut tick = tokio::time::interval(OWNER_CHECK);
            loop {
                tokio::select! {
                    () = accept_rt.shutdown.cancelled() => break,
                    _ = tick.tick() => match keep_socket(&accept_path, inode).await {
                        Ok(None) => {}
                        Ok(Some(new)) => {
                            tracing::warn!("the socket file was removed; made again");
                            Bound { listener, inode } = new;
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "the socket is no longer ours; stopping");
                            accept_rt.shutdown.cancel();
                        }
                    },
                    conn = listener.accept() => match conn {
                        Ok((stream, _)) => {
                            let (r, w) = stream.into_split();
                            tokio::spawn(serve_connection(
                                r,
                                w,
                                Arc::clone(&accept_rt),
                                dispatcher.clone(),
                                ConnectionOptions::default(),
                            ));
                        }
                        Err(e) => {
                            tracing::warn!(error = %e, "accept failed");
                            tokio::time::sleep(Duration::from_millis(50)).await;
                        }
                    },
                }
            }
            inode
        });

        // Before the domains: their start resumes runs (and Captain), and an agent's MCP config
        // names the connector proxy on this port. Started after, the first agents of every
        // restart launched without their connectors (Luke's install, 12/19).
        if let Some(port) = rt.config.web_port
            && !rt.shutdown.is_cancelled()
        {
            self.start_web(port, web_dispatcher, http).await;
        }
        let mut started = Vec::new();
        for (d, background) in self.domains.iter().zip(&self.background) {
            if rt.shutdown.is_cancelled() {
                break;
            }
            if *background && self.safe_mode {
                continue;
            }
            if let Err(e) = Arc::clone(d).start().await {
                tracing::error!(domain = d.name(), error = %e, "domain failed to start");
                rt.shutdown.cancel();
                break;
            }
            started.push(Arc::clone(d));
        }
        if !rt.shutdown.is_cancelled() && rt.phase() == Phase::Starting {
            if self.safe_mode {
                tracing::error!(
                    "crash loop: safe mode, nothing resumed or scheduled; restart cleanly to leave it"
                );
                rt.set_phase(Phase::SafeMode);
            } else {
                rt.set_phase(Phase::Ready);
            }
        }

        rt.shutdown.cancelled().await;
        rt.set_phase(Phase::Draining);
        for d in started.into_iter().rev() {
            d.stop().await;
        }
        if accept.await.is_ok_and(|inode| still_owner(&path, inode)) {
            let _ = std::fs::remove_file(&path);
        }
        Ok(Outcome::Stopped)
    }
}

/// A new socket when its file is gone: whoever tidied it away, agents and people still look for
/// Captain there. An error when another daemon has its own there, or it can't be made again (the
/// home was moved).
async fn keep_socket(path: &Path, inode: u64) -> Result<Option<Bound>, CaptainError> {
    if still_owner(path, inode) {
        return Ok(None);
    }
    let gone = std::fs::metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound);
    if gone && let Acquired::Bound { listener, inode } = acquire_socket(path).await? {
        return Ok(Some(Bound { listener, inode }));
    }
    Err(CaptainError::new(
        ErrorCode::Conflict,
        "another daemon took over",
    ))
}

impl Daemon {
    /// A taken port costs the browser version, not the daemon (§9.4).
    async fn start_web(&self, port: u16, dispatcher: Dispatcher, extra: axum::Router) {
        let deps = WebDeps {
            rt: Arc::clone(&self.rt),
            dispatcher,
            auth: Arc::clone(&self.web.auth),
            confirm: Arc::clone(&self.web.confirm),
            ui_dir: self.rt.config.ui_dir.clone(),
            extra,
        };
        listen(deps, port, self.store.clone()).await;
    }
}

/// `capi daemon run`: the daemon in the foreground until SIGTERM, SIGINT or SIGHUP. Exit 0 also
/// when another daemon already serves (launchd must not restart us).
pub fn run_foreground(config: DaemonConfig) -> Result<i32, CaptainError> {
    let level = if config.var("CAPTAIN_LOG_LEVEL") == Some("debug") {
        "debug"
    } else {
        "info"
    };
    let _ = tracing_subscriber::util::SubscriberInitExt::try_init(log_subscriber(
        level,
        std::io::stderr,
    ));
    crate::open_files::raise_limit();
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .thread_name("captaind")
        .build()
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("tokio runtime: {e}")))?;
    let mut home_lock = None;
    let held = &mut home_lock;
    let end = runtime.block_on(async move {
        let rt = Runtime::new(config, Clock::system())?;
        let shutdown = rt.shutdown.clone();
        tokio::spawn(async move {
            let signal = wait_for_signal().await;
            // Stop first, then say so: the log line is the one step here that can go wrong.
            shutdown.cancel();
            tracing::info!(signal, "shutting down");
        });
        let start_failure = StartFailure(rt.config.home.join(StartFailure::NAME));
        let taken = tokio::select! {
            () = rt.shutdown.cancelled() => return Ok(End::Exit),
            t = home_lock::take(&rt.config.home, &rt.config.socket_path, home_lock::PATIENCE) => {
                t.inspect_err(|e| start_failure.write(e))?
            }
        };
        let Taken::Ours(lock) = taken else {
            tracing::info!("another daemon is running; exiting");
            return Ok(End::Exit);
        };
        *held = Some(lock);
        // A daemon from before the lock may still serve.
        let Some(bound) = Daemon::bind(&rt).await? else {
            tracing::info!("another daemon is running; exiting");
            return Ok::<_, CaptainError>(End::Exit);
        };
        // The socket is ours: say which process serves it, so `capi daemon stop` can stop a
        // daemon that launchd does not manage (one run in the foreground).
        let pid_file = PidFile::write(&rt.config.home);
        let (daemon, store) = assemble(&rt)
            // One damaged in part may open and fail only here.
            .map_err(|e| captain_core::damaged(e, &rt.config.db_path, &rt.config.backups_dir))
            .inspect_err(|e| start_failure.write(e))?;
        start_failure.clear();
        let epoch = i64::try_from(rt.epoch()).unwrap_or(i64::MAX);
        let outcome = daemon.serve_on(bound).await;
        match &outcome {
            Ok(Outcome::Stopped) => {
                // Only an orderly stop counts as clean; anything else is a crash next start.
                let _ = store.command_as("system", |c, ctx| c.daemon_clean_exit(ctx, epoch));
                tracing::info!("stopped");
            }
            Ok(Outcome::AnotherDaemon) => tracing::info!("another daemon is running; exiting"),
            Err(_) => {}
        }
        // Tasks still hold the store, so dropping ours would not close the database. Before the pid
        // file goes: `capi daemon stop` and people take its absence as "safe to copy captain.db".
        if let Err(e) = store.close() {
            tracing::warn!(error = %e, "database not closed cleanly");
        }
        outcome?;
        drop(pid_file);
        Ok(if rt.disk.restarts() {
            End::StartAgain
        } else {
            End::Exit
        })
    })?;
    drop(runtime);
    drop(home_lock);
    Ok(match end {
        End::Exit => 0,
        End::StartAgain => start_again(),
    })
}

/// `$CAPTAIN_HOME/captaind.start-error`: why this daemon could not start and what to do, for `capi`
/// and the app to show (captain-client `start_failure`). Only the log had it, and they said "start
/// the daemon", which failed the same way again.
struct StartFailure(std::path::PathBuf);

impl StartFailure {
    const NAME: &str = "captaind.start-error";

    fn write(&self, e: &CaptainError) {
        let reason = e.body.message.replace('\n', " ");
        let hint = e.body.hint.as_deref().unwrap_or_default();
        if let Err(e) = std::fs::write(&self.0, format!("{reason}\n{hint}\n")) {
            tracing::warn!(error = %e, path = %self.0.display(), "could not write start error");
        }
    }

    fn clear(&self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

enum End {
    Exit,
    StartAgain,
}

/// Becomes a new daemon, in the same process, so also one that nothing watches over. Returns only
/// when that failed, with the exit code that has launchd start one.
fn start_again() -> i32 {
    use std::os::unix::process::CommandExt as _;
    let err = std::env::current_exe().map(|exe| {
        std::process::Command::new(exe)
            .args(std::env::args_os().skip(1))
            .exec()
    });
    tracing::error!(?err, "could not start again");
    75
}

/// `$CAPTAIN_HOME/captaind.pid`, removed when the daemon stops, unless a later daemon wrote its own.
struct PidFile(Option<std::path::PathBuf>);

impl PidFile {
    const NAME: &str = "captaind.pid";

    fn write(home: &Path) -> Self {
        let path = home.join(Self::NAME);
        let tmp = home.join(format!("{}.{}", Self::NAME, std::process::id()));
        let done = std::fs::write(&tmp, format!("{}\n", std::process::id()))
            .and_then(|()| std::fs::rename(&tmp, &path));
        match done {
            Ok(()) => Self(Some(path)),
            Err(e) => {
                // Only `capi daemon stop` of a foreground daemon needs it; serving does not.
                tracing::warn!(error = %e, path = %path.display(), "could not write pid file");
                let _ = std::fs::remove_file(&tmp);
                Self(None)
            }
        }
    }
}

impl Drop for PidFile {
    fn drop(&mut self) {
        let Some(path) = &self.0 else { return };
        let ours =
            std::fs::read_to_string(path).is_ok_and(|s| s.trim() == std::process::id().to_string());
        if ours {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// The daemon's JSON log. Its stderr is often a pipe that outlives no one: a parent that started
/// `capi daemon run` and then exited. tracing-subscriber reports a failed write with `eprintln!`,
/// which panics when stderr is that same closed pipe, so every task that logged died; the signal
/// task among them, and SIGTERM was ignored (#491). A lost log line must cost only the line.
fn log_subscriber<W>(level: &str, writer: W) -> impl tracing::Subscriber + Send + Sync
where
    W: for<'w> tracing_subscriber::fmt::MakeWriter<'w> + Send + Sync + 'static,
{
    tracing_subscriber::fmt()
        .json()
        .with_writer(writer)
        .log_internal_errors(false)
        .with_env_filter(tracing_subscriber::EnvFilter::new(level))
        .finish()
}

/// Crash loop (§7.5): this many crashes within the window put the daemon in safe mode.
const CRASH_LOOP_COUNT: usize = 3;
const CRASH_LOOP_WINDOW_MS: i64 = 60_000;

/// Open the database (after the socket is ours), bump the epoch, decide safe mode, and build
/// every domain on the store (TECH_DESIGN §7.2 steps 1–3).
pub fn assemble(rt: &Arc<Runtime>) -> Result<(Daemon, Arc<Store>), CaptainError> {
    let opts = OpenOptions {
        backups_dir: Some(rt.config.backups_dir.clone()),
        ..OpenOptions::default()
    };
    let (store, backup) = Store::open(Arc::clone(rt), &rt.config.db_path, &opts)?;
    if let Some(b) = backup {
        tracing::info!(path = %b.path.display(), from_version = ?b.schema_version, "database copied before migrating");
    }
    rt.plug_events(Arc::clone(&store) as Arc<dyn crate::events::EventLog>)?;
    rt.plug_scope(Arc::clone(&store) as Arc<dyn crate::permissions::ScopeLookup>)?;
    let start = store.command_as("system", |c, ctx| {
        c.daemon_start(ctx, &rt.config.build_hash)
    })?;
    rt.set_epoch(u64::try_from(start.epoch).unwrap_or(0));
    let window = rt
        .config
        .test_ms("CAPTAIN_TEST_CRASH_WINDOW_MS")
        .and_then(|ms| i64::try_from(ms).ok())
        .unwrap_or(CRASH_LOOP_WINDOW_MS);
    let since = rt.clock.now_ms() - window;
    let recent = start
        .recent_crashes
        .iter()
        .filter_map(|t| crate::clock::ms_from_iso(t))
        .filter(|ms| *ms >= since)
        .count();
    let safe_mode = start.after_crash && recent >= CRASH_LOOP_COUNT;
    if start.after_crash {
        tracing::warn!(epoch = start.epoch, safe_mode, "previous daemon crashed");
    }

    let mut daemon = Daemon::new(Arc::clone(rt));
    daemon
        .set_safe_mode(safe_mode)
        .set_store(Arc::clone(&store));
    let tasks = TaskDomains::build(rt, &store, AgentLimits::default());
    // First to start: spooled hooks, orphans and interrupted runs are dealt with before anything
    // schedules new work.
    let mut run_opts = RunsOptions::from_config(&rt.config, rt.config.vars().clone());
    run_opts.safe_mode = safe_mode;
    let runs = RunsDomain::build(
        rt,
        &store,
        Some(&tasks),
        Arc::new(crate::supervisor::MuxBackend),
        run_opts,
    )?;
    daemon.add(Arc::clone(&runs) as Arc<dyn Domain>);
    // After runs: it resumes Captain once runs are reconciled, and stops before runs stop.
    let captain = crate::domains::captain::CaptainDomain::build(
        rt,
        &store,
        &runs,
        crate::domains::captain::CaptainOptions::from_config(&rt.config),
        safe_mode,
    );
    captain.captain.plug_worktrees(&tasks.worktrees);
    daemon.add(captain);
    daemon.add(crate::domains::events::Events::new(
        Arc::clone(rt),
        Arc::clone(&store),
    ));
    // Not in safe mode, as in TS: the daily schedule starts with the other background work.
    daemon.add_background(crate::domains::backup::Backups::new(
        Arc::clone(rt),
        Arc::clone(&store),
        crate::domains::backup::BackupOptions::from_config(&rt.config),
    ));
    // Not in safe mode: it restarts the daemon, and that is for the person to do there.
    daemon.add_background(crate::domains::disk::Disk::new(
        Arc::clone(rt),
        Arc::clone(&store),
        Arc::clone(&tasks.worktrees),
    ));
    // Also in safe mode: the person can still read and edit tasks, answer asks and read code,
    // and the reply style policy keeps checking (as in TS). Somebody has to tell them of it, too.
    let always: [Arc<dyn Domain>; 6] = [
        Arc::clone(&tasks.asks) as Arc<dyn Domain>,
        Arc::clone(&tasks.tasks) as Arc<dyn Domain>,
        Arc::clone(&tasks.code) as Arc<dyn Domain>,
        Arc::clone(&tasks.reply_style) as Arc<dyn Domain>,
        Arc::clone(&tasks.report) as Arc<dyn Domain>,
        Arc::clone(&tasks.absent) as Arc<dyn Domain>,
    ];
    let names: Vec<&str> = always.iter().map(|d| d.name()).collect();
    for d in tasks.domains() {
        if !names.contains(&d.name()) {
            daemon.add_background(d);
        }
    }
    for d in always {
        daemon.add(d);
    }
    // Not in safe mode: a browser is work, like an agent run.
    daemon.add_background(crate::domains::browser::Browser::new(
        Arc::clone(rt),
        Arc::clone(&store),
        crate::domains::browser::BrowserOptions::from_config(&rt.config),
    ));
    let connectors = connectors(rt, &store)?;
    connectors.plug_cards(Arc::clone(&store));
    runs.runs.plug_mcp_servers(
        Arc::clone(&connectors) as Arc<dyn crate::domains::runs::agent_setup::McpServerSource>
    );
    daemon.add(connectors);
    // Not in safe mode, as in TS: polling and waking agents are background work.
    for d in WatchDomains::build(rt, &store, &tasks, None).domains() {
        daemon.add_background(d);
    }
    Ok((daemon, store))
}

/// Connectors over the browser shell's port (their OAuth redirect and MCP proxy live on it) and
/// the runs table (the proxy takes a live run's token as its credential).
fn connectors(rt: &Arc<Runtime>, store: &Arc<Store>) -> Result<Arc<Connectors>, CaptainError> {
    let weak = Arc::downgrade(rt);
    let tokens = Arc::clone(store);
    Ok(Connectors::new(
        rt.config.home.clone(),
        rt.clock.clone(),
        Connectors::default_http()?,
        Connectors::default_oauth()?,
        Box::new(move || weak.upgrade().and_then(|rt| rt.web_port())),
        Box::new(move |token| {
            use subtle::ConstantTimeEq;
            let rec = tokens.query(|c| c.run_by_token(token)).ok()??;
            let same: bool = rec.run_token.as_bytes().ct_eq(token.as_bytes()).into();
            // A trial variant reaches nothing outside its worktree (§21.2), whatever it was given.
            (same && rec.run.state.is_live() && rec.run.trial_id.is_none())
                .then(|| role_of(rec.run.role))
        }),
    ))
}

/// The name of the first stop signal that arrives.
async fn wait_for_signal() -> &'static str {
    use tokio::signal::unix::{SignalKind, signal};
    let (Ok(mut term), Ok(mut int), Ok(mut hup)) = (
        signal(SignalKind::terminate()),
        signal(SignalKind::interrupt()),
        signal(SignalKind::hangup()),
    ) else {
        tracing::error!("could not install signal handlers");
        return std::future::pending().await;
    };
    tokio::select! {
        _ = term.recv() => "SIGTERM",
        _ = int.recv() => "SIGINT",
        _ = hup.recv() => "SIGHUP",
    }
}
