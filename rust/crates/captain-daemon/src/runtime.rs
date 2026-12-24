//! What every domain shares: settings, clock, bus, phase, shutdown, and the plugs other crates fill
//! (event log and scope lookups from captain-core, run tokens and terminals from the runs domain).

use std::os::unix::fs::{DirBuilderExt as _, PermissionsExt as _};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use captain_protocol::{CaptainError, ErrorCode};
use serde::Serialize;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;

use crate::archiving::Archiving;
use crate::bus::Bus;
use crate::caller::{CallerRun, RunTokens, UserKey};
use crate::clock::Clock;
use crate::config::DaemonConfig;
use crate::domains::absent::Apps;
use crate::domains::disk::DiskState;
use crate::events::{EventLog, MemoryEventLog};
use crate::permissions::{ScopeLookup, TaskRef};
use crate::run_control::{NoRuns, RunControl};
use crate::terminal::{NoTerminals, TerminalHost};
use crate::tokens::ExternalTokens;
use crate::web::WebPorts;

/// The startup phase (TECH_DESIGN §7.2), as `system.status` reports it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    Starting,
    Ready,
    Draining,
    SafeMode,
}

/// Live runs: checks run tokens at hello and counts what still holds a process.
pub trait RunRegistry: RunTokens {
    fn live_count(&self) -> usize;
}

#[derive(Debug)]
pub struct Runtime {
    pub config: DaemonConfig,
    pub clock: Clock,
    pub bus: Bus,
    pub user_key: UserKey,
    /// External tokens (§22.3), checked at hello and by the MCP endpoint.
    pub tokens: ExternalTokens,
    /// Cancelled when the daemon starts to shut down; long-running domain tasks select on it.
    pub shutdown: CancellationToken,
    pub started_at: String,
    pub disk: DiskState,
    pub archiving: Archiving,
    /// Finished subtasks whose merge into their tree, or the card about it, is still under way.
    pub joining: Archiving,
    pub apps: Apps,
    phase: watch::Sender<Phase>,
    epoch: AtomicU64,
    events: OnceLock<Arc<dyn EventLog>>,
    scope: OnceLock<Arc<dyn ScopeLookup>>,
    runs: OnceLock<Arc<dyn RunRegistry>>,
    terminals: OnceLock<Arc<dyn TerminalHost>>,
    web: OnceLock<WebPorts>,
    run_control: OnceLock<Arc<dyn RunControl>>,
}

impl std::fmt::Debug for dyn EventLog {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("EventLog")
    }
}
impl std::fmt::Debug for dyn ScopeLookup {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ScopeLookup")
    }
}
impl std::fmt::Debug for dyn RunRegistry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RunRegistry")
    }
}
impl std::fmt::Debug for dyn RunControl {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("RunControl")
    }
}
impl std::fmt::Debug for dyn TerminalHost {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("TerminalHost")
    }
}

impl Runtime {
    /// Creates the home's directories and loads (or creates) the user key.
    pub fn new(config: DaemonConfig, clock: Clock) -> Result<Arc<Self>, CaptainError> {
        for dir in [
            &config.home,
            &config.runs_dir,
            &config.spool_dir,
            &config.logs_dir,
        ] {
            private_dir(dir)?;
        }
        // A home made by an older build (0755) is tightened too: it holds the database,
        // the user key and the runs' logs.
        std::fs::set_permissions(&config.home, std::fs::Permissions::from_mode(0o700)).map_err(
            |e| {
                CaptainError::new(
                    ErrorCode::Internal,
                    format!("chmod {}: {e}", config.home.display()),
                )
            },
        )?;
        let user_key = UserKey::load_or_create(&config.user_key_path)?;
        Ok(Self::with_key(config, clock, user_key))
    }

    /// No filesystem access: unit tests.
    #[must_use]
    pub fn with_key(config: DaemonConfig, clock: Clock, user_key: UserKey) -> Arc<Self> {
        let (phase, _) = watch::channel(Phase::Starting);
        let started_at = clock.now_iso();
        let tokens = ExternalTokens::new(config.home.join("tokens.json"), clock.clone());
        Arc::new(Self {
            config,
            clock,
            bus: Bus::new(),
            tokens,
            user_key,
            shutdown: CancellationToken::new(),
            started_at,
            disk: DiskState::default(),
            archiving: Archiving::default(),
            joining: Archiving::default(),
            apps: Apps::default(),
            phase,
            epoch: AtomicU64::new(0),
            events: OnceLock::new(),
            scope: OnceLock::new(),
            runs: OnceLock::new(),
            terminals: OnceLock::new(),
            web: OnceLock::new(),
            run_control: OnceLock::new(),
        })
    }

    #[must_use]
    pub fn phase(&self) -> Phase {
        *self.phase.borrow()
    }

    pub fn set_phase(&self, phase: Phase) {
        self.phase.send_replace(phase);
    }

    #[must_use]
    pub fn watch_phase(&self) -> watch::Receiver<Phase> {
        self.phase.subscribe()
    }

    /// Bumped by core on every start (TECH_DESIGN §7.2); clients see it in welcome and status.
    #[must_use]
    pub fn epoch(&self) -> u64 {
        self.epoch.load(Ordering::SeqCst)
    }

    pub fn set_epoch(&self, epoch: u64) {
        self.epoch.store(epoch, Ordering::SeqCst);
    }

    /// The browser shell's ports once it listens; `None` while starting, when off, or when its
    /// port was taken.
    #[must_use]
    pub fn web_ports(&self) -> Option<WebPorts> {
        self.web.get().copied()
    }

    /// The browser shell's port, for links and OAuth redirects.
    #[must_use]
    pub fn web_port(&self) -> Option<u16> {
        self.web_ports().map(|p| p.port)
    }

    pub(crate) fn set_web_ports(&self, ports: WebPorts) {
        let _ = self.web.set(ports);
    }

    // Plugs: each is set once, before the daemon serves. Setting one twice is a wiring bug.

    pub fn plug_events(&self, log: Arc<dyn EventLog>) -> Result<(), CaptainError> {
        self.events.set(log).map_err(|_| twice("event log"))
    }

    pub fn plug_scope(&self, scope: Arc<dyn ScopeLookup>) -> Result<(), CaptainError> {
        self.scope.set(scope).map_err(|_| twice("scope lookup"))
    }

    pub fn plug_runs(&self, runs: Arc<dyn RunRegistry>) -> Result<(), CaptainError> {
        self.runs.set(runs).map_err(|_| twice("run registry"))
    }

    pub fn plug_run_control(&self, rc: Arc<dyn RunControl>) -> Result<(), CaptainError> {
        self.run_control.set(rc).map_err(|_| twice("run control"))
    }

    /// Start, stop and talk to runs; refuses everything until the runs domain is plugged in.
    pub fn run_control(&self) -> &Arc<dyn RunControl> {
        self.run_control
            .get_or_init(|| Arc::new(NoRuns) as Arc<dyn RunControl>)
    }

    pub fn plug_terminals(&self, host: Arc<dyn TerminalHost>) -> Result<(), CaptainError> {
        self.terminals.set(host).map_err(|_| twice("terminal host"))
    }

    /// The event log; an empty in-memory one if nothing was plugged.
    pub fn events(&self) -> &Arc<dyn EventLog> {
        self.events
            .get_or_init(|| Arc::new(MemoryEventLog::default()) as Arc<dyn EventLog>)
    }

    pub fn scope(&self) -> &Arc<dyn ScopeLookup> {
        self.scope
            .get_or_init(|| Arc::new(NoTasks) as Arc<dyn ScopeLookup>)
    }

    pub fn runs(&self) -> &Arc<dyn RunRegistry> {
        self.runs
            .get_or_init(|| Arc::new(NoLiveRuns) as Arc<dyn RunRegistry>)
    }

    pub fn terminals(&self) -> &Arc<dyn TerminalHost> {
        self.terminals
            .get_or_init(|| Arc::new(NoTerminals) as Arc<dyn TerminalHost>)
    }
}

/// Creates `dir` and its missing parents as 0700, as TS did: only the user reads a home.
pub(crate) fn private_dir(dir: &std::path::Path) -> Result<(), CaptainError> {
    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)
        .map_err(|e| {
            CaptainError::new(ErrorCode::Internal, format!("mkdir {}: {e}", dir.display()))
        })
}

fn twice(what: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, format!("{what} plugged twice"))
}

/// Until core is plugged in every task ref is unknown.
#[derive(Debug)]
struct NoTasks;

impl ScopeLookup for NoTasks {
    fn task(&self, r: &str) -> Result<TaskRef, CaptainError> {
        Err(CaptainError::new(
            ErrorCode::NotFound,
            format!("no task {r}"),
        ))
    }
    fn task_of_run(&self, r: &str) -> Result<Option<String>, CaptainError> {
        Err(CaptainError::new(
            ErrorCode::NotFound,
            format!("no run {r}"),
        ))
    }
    fn route_of_ask(&self, r: &str) -> Result<String, CaptainError> {
        Err(CaptainError::new(
            ErrorCode::NotFound,
            format!("no ask {r}"),
        ))
    }
    fn task_of_watch(&self, r: &str) -> Result<Option<String>, CaptainError> {
        Err(CaptainError::new(
            ErrorCode::NotFound,
            format!("no subscription {r}"),
        ))
    }
    fn task_of_thread(&self, r: &str) -> Result<Option<String>, CaptainError> {
        Err(CaptainError::new(
            ErrorCode::NotFound,
            format!("no thread {r}"),
        ))
    }
}

#[derive(Debug)]
struct NoLiveRuns;

impl RunTokens for NoLiveRuns {
    fn verify(&self, _: &str, _: &str) -> Option<CallerRun> {
        None
    }

    fn may_act(&self, _: &str) -> bool {
        false
    }
}

impl RunRegistry for NoLiveRuns {
    fn live_count(&self) -> usize {
        0
    }
}
