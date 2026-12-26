//! Run use cases (§4.6; TS `domains/runs/service.ts`): every entry point (socket, scheduler,
//! subscriptions, recovery) calls these. Process work goes to the [`Supervisor`], translation to
//! the adapter, state to core through the [`Store`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use base64::Engine;
use captain_adapters::{Adapter, AgentEvent, AgentRole, LaunchPlan, Origin, RawSignal};
use captain_core::{Ask, AskKind, Run, RunRecord, RunRole, RunState};
use captain_protocol::{CaptainError, ErrorCode, Id, IdKind};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::{Semaphore, oneshot};

use super::reaper::{Awake, ReaperLimits};
use crate::domains::git::worktrees::Worktrees;
use crate::domains::verify::in_flight::InFlightFile;
use crate::own_lock::lock;
use crate::run_control::StartRunRequest;
use crate::runtime::Runtime;
use crate::store::Store;
use crate::supervisor::{self, ExitInfo, Supervisor, SupervisorHooks};

// Children write `super::agent_setup` and `super::spool`, as this file did before the split.
use super::{agent_setup, spool};

mod activity;
mod approvals;
mod drafts;
pub mod early_exit;
mod early_signal;
mod failed_in_log;
mod failed_turn;
mod follow_up;
mod held;
mod last_answer;
mod lifecycle;
mod limit;
mod network;
mod never_started;
mod new_tools;
mod not_started;
mod outage;
mod own_process;
mod own_tmp;
mod popups;
pub mod posts;
pub use failed_turn::{asks_for_model, not_started_on};
pub use network::host_of as network_host;
pub use new_tools::{Tools, lacks};
pub use records::overtaken;
mod program;
mod program_status;
mod quiet_resume;
mod recall;
mod records;
mod recovery;
mod reopened;
mod resume_again;
mod reviving;
mod safe_mode;
mod session_home;
mod signals;
mod signing;
mod start;
mod start_again;
mod started_over;
mod trust;
mod unanswered;
mod unchecked;
mod unread;
mod variants;
mod written;
use start_again::StartAgain;

/// Starts of one request at a trust dialog before the person is asked instead (#173).
const MAX_TRUST_STARTS: u32 = 3;

/// The last signal of a run the daemon stopped at Claude's trust dialog and started again as a
/// new run (`resumedFrom` → this one). Its end is not news: the request carries on.
pub const RESTARTED_AT_TRUST: &str = "restarted:workspace_trust";

/// The last signal of a run stopped to start again on another model (`failed_turn.rs`).
pub const RESTARTED_ON_MODEL: &str = "restarted:model";

/// The last signal of a run the person stopped themselves. The app says so by it (real Claude, 12/25:
/// "Not running" beside a task they had stopped).
pub const STOPPED_BY_PERSON: &str = "person:stop";

/// How the last signal ends of a turn that left a command of its own running.
pub const IN_BACKGROUND: &str = ":background";

/// `lastSignal` of a run held queued because Claude would stop at its trust dialog.
pub const BLOCKED_AT_TRUST: &str = "blocked:workspace_trust";

/// Did this run end only because the daemon started its work again in a new run?
#[must_use]
pub fn ended_for_restart(run: &Run) -> bool {
    run.state.is_terminal()
        && matches!(
            run.last_signal.as_deref(),
            Some(RESTARTED_AT_TRUST | RESTARTED_ON_MODEL)
        )
}

/// Appended to a permission ask that only the agent's own dialog can answer.
pub const ANSWER_IN_TERMINAL: &str = "Answer it in the run's terminal.";

/// Whether allow/deny in Captain can still reach the agent (`ask.decide` would not refuse it).
#[must_use]
pub fn decidable_in_captain(ask: &Ask) -> bool {
    ask.kind == AskKind::Permission && !ask.body.ends_with(ANSWER_IN_TERMINAL)
}

/// How a message-not-delivered ask begins: how the run's end finds it again.
const NOT_DELIVERED: &str = "A message could not be delivered safely";

/// First message of a resumed session (§7.5). The agent reads it, so it is plain English.
const RESUME_NOTE_LOSSLESS: &str =
    "Quoll restarted and your session was resumed. Nothing was lost; continue with your task.";
const RESUME_NOTE_LOSSY: &str = "Your process was interrupted (Quoll restarted) while you were in the middle of a step. The last tool call may not have completed: check the state of your working directory before you continue.";
const RESUME_NOTE_BACKGROUND: &str = "Quoll restarted and your session was resumed, but the background tasks and processes you had running were killed. Check which of them you still need and start them again.";

/// Where the last turn's end is recorded in a run directory (read after a crash).
const TURN_FILE: &str = "turn.json";

/// A task's brief as a run's first message: title, brief, acceptance.
#[must_use]
pub fn task_brief(title: &str, brief: &str, acceptance: &str) -> String {
    let done = if acceptance.is_empty() {
        String::new()
    } else {
        format!("Done when:\n{acceptance}")
    };
    [title, brief, done.as_str()]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n")
}

/// Events after which an agent is past any permission dialog it showed.
fn moved_on(e: &AgentEvent) -> bool {
    matches!(
        e,
        AgentEvent::ToolCall { .. }
            | AgentEvent::TurnStarted
            | AgentEvent::UserInput { .. }
            | AgentEvent::TurnEnded { .. }
            | AgentEvent::Interrupted
            | AgentEvent::SessionEnded { .. }
            | AgentEvent::Error { .. }
    )
}

/// A run needs the person (TS bus `run.needs_user`); permission asks are not announced this way.
#[derive(Debug, Clone)]
pub struct RunNeedsUser {
    pub run_id: String,
    pub kind: &'static str,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NeedsUser {
    WorkspaceTrust,
    MessageNotDelivered,
    Permission,
}

/// What the agent sandbox gets from the daemon's environment (§22.2).
#[derive(Debug, Clone)]
pub struct SandboxEnv {
    pub user_home: String,
    pub allowed_domains: Vec<String>,
}

/// The runs domain's knobs, read from the daemon config (TS `config.ts` + `RunsDomainOptions`).
#[derive(Debug, Clone)]
pub struct RunsOptions {
    pub home: PathBuf,
    pub socket_path: PathBuf,
    pub runs_dir: PathBuf,
    /// Holds each run's own temporary directory (`run_tmp.rs`).
    pub tmp_root: PathBuf,
    pub spool_dir: PathBuf,
    pub worktrees_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub cap_path: String,
    /// Programs named by hand, by adapter id.
    pub agent_paths: BTreeMap<String, String>,
    pub sandbox: Option<SandboxEnv>,
    pub host_env: BTreeMap<String, String>,
    pub default_model: String,
    pub probe_delay: Duration,
    pub start_gate: Duration,
    pub start_settle: Duration,
    pub approval_wait: Duration,
    pub reaper: ReaperLimits,
    pub resume_grace_ms: i64,
    /// Tests: the pause before each new try at a session (`resume_again.rs`).
    pub resume_again: Option<Duration>,
    /// How long the scheduler holds a leader's news before sending it.
    pub news_settle: Duration,
    pub grace: Duration,
    pub keyframe_every: Option<Duration>,
    /// Test mode: the harness's fake agent (entry script, node binary) instead of claude.
    pub fake_agent: Option<(String, String)>,
    /// Crash loop: nothing is resumed; each interrupted run gets an ask and waits for the next
    /// normal start.
    pub safe_mode: bool,
    /// Whether the scheduler starts agents by itself.
    pub scheduled: bool,
    /// Tests: the first pause before a start that failed at once is tried again.
    pub start_again: Option<Duration>,
}

impl RunsOptions {
    /// Where the Claude Code that agents run keeps `.claude.json` (their env carries the same
    /// `CLAUDE_CONFIG_DIR` and `HOME`).
    #[must_use]
    pub fn claude_config_home(&self) -> Option<PathBuf> {
        supervisor::trust::claude_config_home(|k| self.host_env.get(k).map(String::as_str))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Queued {
    text: String,
    msg_id: String,
    origin: Origin,
}

#[derive(Debug, Clone)]
struct Request {
    req: StartRunRequest,
    tries: u32,
    /// Started again because the person chose another model, not at the trust dialog.
    new_model: bool,
}

/// A start that replaces a run stopped at the trust dialog, with the messages it never got.
#[derive(Debug, Clone)]
struct Restart {
    tries: u32,
    of: String,
    carry: Vec<Queued>,
}

/// What one interrupted run looked like when its daemon died (§7.3).
#[derive(Debug, Clone)]
pub struct InterruptedRun {
    pub run: RunRecord,
    pub was: RunState,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct RecoveryReport {
    pub resumed: Vec<String>,
    /// Resumed, but the session may have lost a step: an `interrupted` ask was left (§7.5).
    pub lossy: Vec<String>,
    /// Not resumed (no session, adapter cannot, or the start failed): an ask was left.
    pub asked: Vec<String>,
}

#[derive(Default)]
struct State {
    plans: HashMap<String, LaunchPlan>,
    /// Tasks an agent is being started on that has no run yet; a task twice for two starts.
    preparing: Vec<String>,
    /// Runs the daemon stops because their work is finished: they end `exited`, not `killed`.
    finishing: HashSet<String>,
    left_unanswered: unanswered::Left,
    /// Trial variants a restart cut off, and what they were doing (`variants.rs`).
    cut_variants: HashMap<String, RunState>,
    /// Runs told to stop, until they end: what they still do in that time changes no status.
    stopping: HashSet<String>,
    /// Runs the person stopped: their end is no news for Captain (desktop acceptance 12/20),
    /// and a leader's unread messages wait (`held.rs`).
    stopped_by_person: HashSet<String>,
    queued: HashMap<String, Vec<Queued>>,
    probing: HashSet<String>,
    /// Permission asks whose hook is still open, waiting for the person's decision.
    awaiting: HashSet<String>,
    /// What the person allowed outside the sandbox for the rest of a task, by task
    /// (`Adapter::exact_call`). Kept in memory only: after a restart the person is asked again.
    allowed_calls: HashSet<(String, String)>,
    /// Runs taken over while a terminal-only permission ask was open: handed back once it closes.
    for_dialog: HashSet<String>,
    /// Last pty output per run (clock ms) and when it was last written to the row (§6.2).
    last_output: HashMap<String, (i64, i64)>,
    awake: Awake,
    tmp_swept_at: Option<i64>,
    /// Runs started by recovery, until their resume has held for the grace period (§7.5).
    resuming: HashMap<String, (i64, resume_again::Again)>,
    /// Sessions that only answer about a finished task (`follow_up.rs`). Never resumed by recovery,
    /// so they need no column.
    follow_ups: HashSet<String>,
    /// Runs whose agent never asks in its terminal (a worker without the full sandbox): only Captain's
    /// card can answer them, taken over or not.
    asks_only_here: HashSet<String>,
    /// Runs whose own repository's commands need no card (`Adapter::runs_own_code`). Not those of
    /// `agents.workerLimits: sandbox`: whoever set that wants to be asked.
    own_code_free: HashSet<String>,
    /// Runs resumed by a message to an ended run.
    written_to: HashSet<String>,
    /// Runs resumed though the daemon stopped before the agent said anything (`recovery.rs`).
    nothing_said: HashSet<String>,
    /// When the newest start of a task's agent read its brief, by task (`reopened.rs`).
    briefed_again: HashMap<String, String>,
    /// Exits that arrived before the row left `queued` (a process that dies at once).
    early_exits: HashMap<String, ExitInfo>,
    /// What hooks that arrived before then said the run does (`early_signal.rs`).
    early_states: HashMap<String, RunState>,
    /// Agent programs that were started since the daemon runs.
    programs: HashSet<String>,
    /// The connectors each run was started with, by run (`new_tools.rs`).
    tools: HashMap<String, Tools>,
    trust_retries: HashMap<String, Request>,
    requests: HashMap<String, Request>,
    /// What went into Captain's session, and from whom (`written.rs`).
    written: written::Written,
    /// The start gate's release for each run still starting; `true` = after the settle pause.
    starting: HashMap<String, oneshot::Sender<bool>>,
    /// Runs the daemon's own shutdown is ending: their rows stay live for the next daemon (#246).
    shutdown_stops: HashSet<String>,
    /// Messages given to an agent, until it has read them: Claude holds what a busy one gets in its
    /// own queue (#651). Kept on disk too (`unread.rs`).
    unread: HashMap<String, Vec<unread::Sent>>,
    /// Per run, the message typed last; held while one is typed (`unread.rs`).
    typing: HashMap<String, Arc<tokio::sync::Mutex<Option<String>>>>,
    /// Per run, its own Claude process, as its hooks name it (`own_process.rs`).
    claude_pids: HashMap<String, i32>,
    /// Runs whose process ended with this daemon: the next one resumes them.
    left_for_next: HashSet<String>,
    /// Captain's ended runs: what they left unread is on disk for the next session (`unread.rs`),
    /// and a send that was still under way may only add to it.
    left_for_captain: HashSet<String>,
    /// Runs whose terminal cannot take the person's words now: they wait in `queued` (`drafts.rs`).
    holding: HashSet<String>,
    /// Runs whose agent said since its last turn's end that it does nothing (`on_its_queue`).
    rested: HashSet<String>,
    /// Runs whose `queued` messages are being given to them: the person's next words go behind.
    flushing: HashSet<String>,
    /// The person's answer per run and host on a network card (#603): `true` = allowed.
    net_decided: HashMap<(String, String), bool>,
}

pub struct Runs {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    pub(super) sup: Arc<Supervisor>,
    adapters: HashMap<String, Arc<dyn Adapter>>,
    worktrees: Option<Arc<Worktrees>>,
    pub(super) opts: RunsOptions,
    st: Mutex<State>,
    /// Agents start one at a time (#149): a starting claude writes back the ~/.claude.json it read
    /// at its start, and a trust entry written for the next run in that window was wiped (Mac
    /// mini, two runs 0.4 s apart). The next spawn waits until the previous agent's session has
    /// started and the settle pause has passed, it has exited, or the gate's timeout has passed.
    gate: Arc<Semaphore>,
    /// Never held over a store call: it is asked under the store lock too.
    start_again: Mutex<StartAgain>,
    started_over: Mutex<started_over::StartedOver>,
    /// The same holds for this one.
    limit: Mutex<limit::LimitState>,
    outages: Mutex<outage::Outages>,
    /// Captain is told to go on in its own way.
    pub(super) captain: std::sync::OnceLock<Arc<dyn crate::run_control::CaptainInbox>>,
    /// What each agent works on right now (`activity.rs`).
    activities: Mutex<activity::Activities>,
    /// How far each run's session log was read for refused calls (`unchecked.rs`).
    checked_logs: Mutex<HashMap<String, u64>>,
    /// Messages that are safe but whose sender has no answer yet (`unanswered.rs`).
    unanswered: InFlightFile<unanswered::Unanswered>,
    /// Held while a message resumes an ended run.
    reviving: reviving::Reviving,
    /// The connectors' proxy servers, once the connectors domain plugs them in.
    mcp_proxy: std::sync::OnceLock<Arc<dyn super::agent_setup::McpServerSource>>,
    me: Weak<Runs>,
}

impl std::fmt::Debug for Runs {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Runs").finish_non_exhaustive()
    }
}

/// Supervisor callbacks into the service, which owns the supervisor: a weak link breaks the cycle.
struct Hooks(Weak<Runs>);

impl SupervisorHooks for Hooks {
    fn stream_line(&self, run_id: &str, line: Value) {
        if let Some(r) = self.0.upgrade() {
            r.ingest(run_id, &RawSignal::Stream { data: line }, None);
        }
    }
    fn screen_changed(&self, run_id: &str) {
        if let Some(r) = self.0.upgrade() {
            r.on_screen_changed(run_id);
        }
    }
    fn exited(&self, run_id: &str, info: ExitInfo) {
        if let Some(r) = self.0.upgrade() {
            r.on_exited(run_id, info);
        }
    }
    fn program_status(&self, run_id: &str, status: supervisor::ProgramStatus) {
        if let Some(r) = self.0.upgrade() {
            r.on_program_status(run_id, &status);
        }
    }
    fn typed(&self, run_id: &str, line: String) {
        if let Some(r) = self.0.upgrade() {
            // Captain's terminal is its chat, already the conversation: nothing to note on a task.
            if r.get(run_id).is_ok_and(|run| run.role == RunRole::Captain) {
                lock(&r.st).written.typed(run_id, &line);
                return;
            }
            r.rt.bus.emit(&crate::run_control::PersonTyped {
                run_id: run_id.to_owned(),
                text: line,
                sent: false,
            });
        }
    }
}

fn conflict(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Conflict, msg)
}

fn validation(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Validation, msg)
}

fn internal(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::Internal, msg)
}

fn agent_role(r: RunRole) -> AgentRole {
    match r {
        RunRole::Captain => AgentRole::Captain,
        RunRole::Leader => AgentRole::Leader,
        RunRole::Worker => AgentRole::Worker,
        RunRole::Verifier => AgentRole::Verifier,
    }
}

fn agent_state(s: RunState) -> captain_adapters::RunState {
    use captain_adapters::RunState as A;
    match s {
        RunState::Queued => A::Queued,
        RunState::Starting => A::Starting,
        RunState::Working => A::Working,
        RunState::Idle => A::Idle,
        RunState::WaitingPermission => A::WaitingPermission,
        RunState::Errored => A::Errored,
        RunState::Stuck => A::Stuck,
        RunState::Exited => A::Exited,
        RunState::Killed => A::Killed,
        RunState::Interrupted => A::Interrupted,
    }
}

fn source_name(raw: &RawSignal) -> (&'static str, String) {
    match raw {
        RawSignal::Hook { name, .. } => ("hook", name.clone()),
        RawSignal::Stream { data } => (
            "stream",
            data.get("type")
                .and_then(Value::as_str)
                .unwrap_or("unknown")
                .to_owned(),
        ),
        RawSignal::Screen(_) => ("screen", "probe".to_owned()),
        RawSignal::Log(_) => ("log", "turn".to_owned()),
    }
}

impl Runs {
    #[must_use]
    pub fn new(
        rt: Arc<Runtime>,
        store: Arc<Store>,
        worktrees: Option<Arc<Worktrees>>,
        mut adapters: HashMap<String, Arc<dyn Adapter>>,
        backend: Arc<dyn supervisor::Backend>,
        opts: RunsOptions,
    ) -> Arc<Self> {
        if let Some((entry, node)) = &opts.fake_agent {
            for a in adapters.values_mut() {
                *a = Arc::new(super::fake_agent::FakeAgent {
                    inner: Arc::clone(a),
                    entry: entry.clone(),
                    node_path: node.clone(),
                    host_env: opts.host_env.clone(),
                });
            }
        }
        let start_again = opts.start_again;
        let unanswered = InFlightFile::named(&opts.home, unanswered::FILE);
        Arc::new_cyclic(|me: &Weak<Runs>| {
            let mut so = supervisor::SupervisorOptions::new(
                opts.runs_dir.clone(),
                Arc::new(Hooks(me.clone())),
                rt.clock.clone(),
            );
            so.backend = backend;
            so.grace = opts.grace;
            if let Some(every) = opts.keyframe_every {
                so.keyframe_every = every;
            }
            if let Some(home) = opts.claude_config_home() {
                so.trust = Arc::new(supervisor::trust::ClaudeTrustGate {
                    grant: supervisor::trust::GrantOptions {
                        home,
                        backup_dir: opts.backups_dir.clone(),
                    },
                    owned: supervisor::trust::OwnedDirs {
                        worktrees: opts.worktrees_dir.clone(),
                        artifacts: worktrees.as_ref().map(|w| w.artifacts_dir()),
                    },
                });
            }
            Self {
                sup: Supervisor::new(so),
                rt,
                store,
                adapters,
                worktrees,
                opts,
                st: Mutex::new(State::default()),
                gate: Arc::new(Semaphore::new(1)),
                limit: Mutex::default(),
                outages: Mutex::default(),
                captain: std::sync::OnceLock::new(),
                activities: Mutex::default(),
                checked_logs: Mutex::default(),
                start_again: Mutex::new(StartAgain::new(start_again)),
                started_over: Mutex::default(),
                unanswered,
                reviving: reviving::Reviving::default(),
                mcp_proxy: std::sync::OnceLock::new(),
                me: me.clone(),
            }
        })
    }

    fn me(&self) -> Option<Arc<Self>> {
        self.me.upgrade()
    }

    #[must_use]
    pub fn rt(&self) -> &Arc<Runtime> {
        &self.rt
    }

    #[must_use]
    pub fn supervisor(&self) -> &Arc<Supervisor> {
        &self.sup
    }

    fn adapter(&self, id: &str) -> Result<Arc<dyn Adapter>, CaptainError> {
        self.adapters
            .get(id)
            .cloned()
            .ok_or_else(|| internal(format!("no adapter {id}")))
    }

    fn plan_of(&self, run_id: &str) -> Option<LaunchPlan> {
        lock(&self.st).plans.get(run_id).cloned()
    }

    /// `run.log`: path of a run's output log.
    pub fn log_path(&self, r: &str) -> Result<PathBuf, CaptainError> {
        Ok(PathBuf::from(self.record(r)?.log_path))
    }
}

fn uuid_v4() -> String {
    // The session ref and message ids only need to be unique; UUIDv7 is what the crate has.
    let id = Id::new(IdKind::Run);
    let hex = id
        .as_str()
        .split_once('_')
        .map_or("", |(_, h)| h)
        .to_owned();
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

/// 24 random bytes, base64url: what an agent's `capi` presents (§10.4).
fn run_token() -> String {
    use rand::RngCore;
    let mut b = [0u8; 24];
    rand::rng().fill_bytes(&mut b);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(b)
}

/// The trial a replacement run keeps (§21): a resumed variant is still that variant.
fn run_trial(
    trial_id: Option<&String>,
    variant: Option<i64>,
) -> Option<captain_core::domains::runs::RunTrial> {
    Some(captain_core::domains::runs::RunTrial {
        trial_id: trial_id?.clone(),
        variant: variant?,
    })
}
