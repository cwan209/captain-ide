//! Run use cases (§4.6; TS `domains/runs/service.ts`): every entry point (socket, scheduler,
//! subscriptions, recovery) calls these. Process work goes to the [`Supervisor`], translation to
//! the adapter, state to core through the [`Store`].

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use base64::Engine;
use captain_adapters::{
    Adapter, AgentEvent, AgentRole, ApprovalDecision, Approvals, BlockedKind, LaunchKind,
    LaunchPlan, MessageSource, Origin, Place, RawSignal, RunContext, SandboxSpec, ScreenProbe,
    SpawnSpec,
};
use captain_core::domains::asks::{DismissParams, RerouteParams};
use captain_core::domains::runs::RunPage;
use captain_core::{
    Ask, AskKind, AskState, Confidence, CreateAskParams, CreateRunParams, Run, RunListParams,
    RunPurpose, RunRecord, RunRole, RunState, StartedParams, TouchParams, TransitionParams,
    UpdateRunParams, UsageParams,
};
use captain_protocol::{CaptainError, ErrorCode, Id, IdKind};
use serde::Serialize;
use serde_json::Value;
use tokio::sync::{Semaphore, mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::policy::{with_role_rules, with_trial_rules};
use super::reaper::{ReaperLimits, stuck_runs};
use super::reduce::state_after;
use crate::domains::git::worktrees::Worktrees;
use crate::events::Committed;
use crate::run_control::{AgentEventMsg, RunChanged, SendOutcome, StartRunRequest, StopOptions};
use crate::runtime::Runtime;
use crate::store::Store;
use crate::supervisor::{self, DeliverResult, ExitInfo, StartResult, Supervisor, SupervisorHooks};

/// Starts of one request at a trust dialog before the person is asked instead (#173).
const MAX_TRUST_STARTS: u32 = 3;

/// The last signal of a run the daemon stopped at Claude's trust dialog and started again as a
/// new run (`resumedFrom` → this one). Its end is not news: the request carries on.
pub const RESTARTED_AT_TRUST: &str = "restarted:workspace_trust";

/// `lastSignal` of a run held queued because Claude would stop at its trust dialog.
pub const BLOCKED_AT_TRUST: &str = "blocked:workspace_trust";

/// Did this run end only because the daemon started its work again in a new run?
#[must_use]
pub fn ended_for_restart(run: &Run) -> bool {
    run.state.is_terminal() && run.last_signal.as_deref() == Some(RESTARTED_AT_TRUST)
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
    "Captain restarted and your session was resumed. Nothing was lost; continue with your task.";
const RESUME_NOTE_LOSSY: &str = "Your process was interrupted (Captain restarted) while you were in the middle of a step. The last tool call may not have completed: check the state of your working directory before you continue.";
const RESUME_NOTE_BACKGROUND: &str = "Captain restarted and your session was resumed, but the background tasks and processes you had running were killed. Check which of them you still need and start them again.";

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
    pub spool_dir: PathBuf,
    pub worktrees_dir: PathBuf,
    pub backups_dir: PathBuf,
    pub cap_path: String,
    pub agent_path: Option<String>,
    pub sandbox: Option<SandboxEnv>,
    pub host_env: BTreeMap<String, String>,
    pub default_model: String,
    pub probe_delay: Duration,
    pub start_gate: Duration,
    pub start_settle: Duration,
    pub approval_wait: Duration,
    pub reaper: ReaperLimits,
    pub resume_grace_ms: i64,
    pub grace: Duration,
    pub keyframe_every: Option<Duration>,
    /// Test mode: the harness's fake agent (entry script, node binary) instead of claude.
    pub fake_agent: Option<(String, String)>,
    /// Crash loop: nothing is resumed, each interrupted run gets an ask.
    pub safe_mode: bool,
}

#[derive(Debug, Clone)]
struct Queued {
    text: String,
    msg_id: String,
    origin: Origin,
}

#[derive(Debug, Clone)]
struct Request {
    req: StartRunRequest,
    tries: u32,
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
    /// Runs the daemon stops because their work is finished: they end `exited`, not `killed`.
    finishing: HashSet<String>,
    queued: HashMap<String, Vec<Queued>>,
    probing: HashSet<String>,
    /// Permission asks whose hook is still open, waiting for the person's decision.
    awaiting: HashSet<String>,
    /// Runs taken over while a terminal-only permission ask was open: handed back once it closes.
    for_dialog: HashSet<String>,
    /// Last pty output per run (clock ms) and when it was last written to the row (§6.2).
    last_output: HashMap<String, (i64, i64)>,
    /// Runs started by recovery, until their resume has held for the grace period (§7.5).
    resuming: HashMap<String, (i64, String)>,
    /// Exits that arrived before the row left `queued` (a process that dies at once).
    early_exits: HashMap<String, ExitInfo>,
    trust_retries: HashMap<String, Request>,
    requests: HashMap<String, Request>,
    /// The start gate's release for each run still starting; `true` = after the settle pause.
    starting: HashMap<String, oneshot::Sender<bool>>,
    /// Runs the daemon's own shutdown is ending: their rows stay live for the next daemon (#246).
    shutdown_stops: HashSet<String>,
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
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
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
            if let Some(home) = opts.host_env.get("HOME").filter(|h| !h.is_empty()) {
                so.trust = Arc::new(supervisor::trust::ClaudeTrustGate {
                    grant: supervisor::trust::GrantOptions {
                        home: PathBuf::from(home),
                        backup_dir: opts.backups_dir.clone(),
                    },
                    owned_root: opts.worktrees_dir.clone(),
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

    // ---- core access -------------------------------------------------------------------------

    pub fn get(&self, r: &str) -> Result<Run, CaptainError> {
        Ok(self.store.query(|c| c.run_get(r))?.run)
    }

    pub fn record(&self, r: &str) -> Result<RunRecord, CaptainError> {
        self.store.query(|c| c.run_record(r))
    }

    pub fn list(&self, p: &RunListParams) -> Result<RunPage, CaptainError> {
        self.store.query(|c| c.run_list(p))
    }

    fn changed(&self, rec: &RunRecord) {
        self.rt.bus.emit(&RunChanged(rec.run.clone()));
    }

    fn create(&self, p: &CreateRunParams, actor: &str) -> Result<RunRecord, CaptainError> {
        let rec = self
            .store
            .command_as(actor, |c, ctx| c.run_create(ctx, p))?
            .run;
        self.changed(&rec);
        Ok(rec)
    }

    /// A legal transition, or `None` when the table forbids it (a late hook must not move a run
    /// back).
    #[allow(clippy::option_option)]
    fn transition(
        &self,
        id: &str,
        to: RunState,
        confidence: Confidence,
        signal: &str,
        exit_code: Option<Option<i64>>,
    ) -> Option<RunRecord> {
        let p = TransitionParams {
            id: id.to_owned(),
            to,
            confidence,
            signal: Some(signal.to_owned()),
            exit_code,
        };
        match self
            .store
            .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        {
            Ok(r) => {
                self.changed(&r.run);
                Some(r.run)
            }
            Err(e) if e.body.code == ErrorCode::Conflict => None,
            Err(e) => {
                tracing::error!(run_id = id, error = %e, "run transition failed");
                None
            }
        }
    }

    fn touch(&self, id: &str, signal: Option<String>, output_at: Option<String>) {
        let p = TouchParams {
            id: id.to_owned(),
            signal,
            output_at,
        };
        // No events: liveness only (the row may not exist yet for output before create returns).
        let _ = self
            .store
            .command_as("system", |c, ctx| c.run_touch(ctx, &p));
    }

    fn update(&self, p: &UpdateRunParams, actor: &str) -> Result<RunRecord, CaptainError> {
        let rec = self
            .store
            .command_as(actor, |c, ctx| c.run_update(ctx, p))?
            .run;
        self.changed(&rec);
        Ok(rec)
    }

    fn ask(
        &self,
        run_id: &str,
        task_id: Option<String>,
        kind: AskKind,
        body: String,
        request_id: Option<String>,
    ) {
        let p = CreateAskParams {
            body,
            task_id,
            run_id: Some(run_id.to_owned()),
            kind: Some(kind),
            route_to: None,
            request_id,
        };
        if let Err(e) = self
            .store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        {
            tracing::error!(run_id, error = %e, "could not file an ask");
        }
    }

    fn get_ask(&self, id: &str) -> Option<Ask> {
        self.store.query(|c| c.ask_get(id)).ok().map(|a| a.ask)
    }

    fn dismiss(&self, id: &str, reason: &str) {
        let p = DismissParams {
            id: id.to_owned(),
            reason: Some(reason.to_owned()),
        };
        let _ = self
            .store
            .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p));
    }

    fn reroute(&self, from: String, to: String, reason: String) {
        let p = RerouteParams { from, to, reason };
        if let Err(e) = self
            .store
            .command_as("system", |c, ctx| c.ask_reroute(ctx, &p))
        {
            tracing::warn!(error = %e, "could not reroute asks");
        }
    }

    /// Asks routed to a leader that ended go to the person, so nothing waits on a dead run (§5.4).
    fn reroute_from_leader(&self, run_id: &str) {
        self.reroute(
            format!("leader:{run_id}"),
            "user".into(),
            format!("leader run {run_id} ended"),
        );
    }

    /// A leader resumed after a restart keeps the asks routed to the run it carries on (§7.5).
    fn reroute_leader(&self, from: &str, to: &str) {
        self.reroute(
            format!("leader:{from}"),
            format!("leader:{to}"),
            format!("leader run {from} resumed as {to}"),
        );
    }

    // ---- queries -----------------------------------------------------------------------------

    #[must_use]
    pub fn live_count(&self) -> usize {
        self.store
            .query(captain_core::Core::runs_active)
            .map_or(0, |rs| rs.iter().filter(|r| r.run.state.is_live()).count())
    }

    /// A run credential (§10.4): the token must belong to this live run.
    #[must_use]
    pub fn verify_token(&self, run_id: &str, token: &str) -> Option<RunRecord> {
        use subtle::ConstantTimeEq;
        let rec = self.store.query(|c| c.run_by_token(token)).ok()??;
        let same: bool = rec.run_token.as_bytes().ct_eq(token.as_bytes()).into();
        (same && rec.run.id == run_id).then_some(rec)
    }

    /// The run's directory under runs/.
    #[must_use]
    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.sup.run_dir(run_id)
    }

    /// `run.screen`: the last lines of a live terminal and whether it is at an empty prompt.
    pub fn screen(&self, r: &str, lines: usize) -> Result<Value, CaptainError> {
        let run = self.get(r)?;
        let (Some((text, cols, rows)), Some(probe)) =
            (self.sup.text(&run.id, lines), self.sup.probe(&run.id))
        else {
            return Err(conflict(format!("run {} has no live terminal", run.id))
                .with_hint("ended runs replay from their log"));
        };
        let at = self.adapter(&run.adapter)?.is_at_input_prompt(&probe);
        Ok(serde_json::json!({ "text": text, "cols": cols, "rows": rows, "atInputPrompt": at }))
    }

    // ---- takeover ----------------------------------------------------------------------------

    fn terminal_asks(&self, run_id: &str) -> Vec<Ask> {
        self.store
            .query(|c| c.ask_open_permissions_of_run(run_id))
            .unwrap_or_default()
            .into_iter()
            .map(|p| p.ask)
            .filter(|a| !decidable_in_captain(a))
            .collect()
    }

    /// `run.takeover`: the person's keystrokes reach the pty only while this is on (§7.3).
    pub fn takeover(&self, r: &str, on: bool, actor: &str) -> Result<Run, CaptainError> {
        let run = self.get(r)?;
        if on && !self.sup.has(&run.id) {
            return Err(validation(format!(
                "run {} has no live terminal to take over",
                run.id
            )));
        }
        self.update(
            &UpdateRunParams {
                id: run.id.clone(),
                taken_over: Some(on),
                ..UpdateRunParams::default()
            },
            actor,
        )?;
        self.sup.set_taken_over(&run.id, on);
        // Taken over to answer a dialog only the terminal can answer: hand it back once that is
        // done, or the run stays "taken over" and Captain's messages wait (web, Mac mini 12/17).
        let for_dialog = on && !self.terminal_asks(&run.id).is_empty();
        let mut st = lock(&self.st);
        if for_dialog {
            st.for_dialog.insert(run.id.clone());
        } else {
            st.for_dialog.remove(&run.id);
        }
        drop(st);
        self.get(&run.id)
    }

    fn hand_back_after_dialog(&self, run_id: &str) {
        if !lock(&self.st).for_dialog.contains(run_id) || !self.terminal_asks(run_id).is_empty() {
            return;
        }
        lock(&self.st).for_dialog.remove(run_id);
        let Ok(run) = self.get(run_id) else { return };
        if !run.taken_over || run.state.is_terminal() {
            return;
        }
        let _ = self.update(
            &UpdateRunParams {
                id: run_id.to_owned(),
                taken_over: Some(false),
                ..UpdateRunParams::default()
            },
            "system",
        );
        self.sup.set_taken_over(run_id, false);
    }

    // ---- start -------------------------------------------------------------------------------

    /// `trial`: a trial variant (§21.2) reaches nothing outside its worktree, so it gets no
    /// push directory and no SSH agent even as a worker.
    async fn sandbox_for(&self, cwd: &str, role: RunRole, trial: bool) -> Option<SandboxSpec> {
        let sb = self.opts.sandbox.as_ref()?;
        let wt = self.worktrees.as_ref();
        let plain = wt.is_some_and(|w| w.is_plain_path(Path::new(cwd)));
        let git_common_dir = match wt {
            Some(w) if !plain => w.common_dir(Path::new(cwd)).await,
            _ => None,
        };
        // Only workers push and fetch (Luke 12/17: a worker fixing a conflict could not fetch).
        let worker = role == RunRole::Worker && !trial;
        let ssh = worker
            .then(|| self.opts.host_env.get("SSH_AUTH_SOCK").cloned())
            .flatten()
            .filter(|s| !s.is_empty());
        let push_dir = match wt {
            Some(w) if worker && !plain => w.local_origin_dir(Path::new(cwd)).await,
            _ => None,
        };
        Some(SandboxSpec {
            captain_home: self.opts.home.display().to_string(),
            socket_path: self.opts.socket_path.display().to_string(),
            user_home: sb.user_home.clone(),
            git_common_dir,
            push_dirs: push_dir.map(|d| vec![d]),
            allowed_domains: sb.allowed_domains.clone(),
            secret_files: None,
            allow_escape: None,
            auto_allow: None,
            read_only_dirs: None,
            allow_local_binding: None,
            ssh_agent_socket: ssh,
        })
    }

    /// Claude would stop at its trust dialog in `dir` (TS `Supervisor.trustBlocked`): untrusted,
    /// and not a directory Captain made itself, whose trust the daemon may write.
    pub async fn trust_blocked(&self, dir: &str) -> bool {
        use supervisor::trust::{
            GrantOptions, TrustState, claude_trust, grant_claude_trust, is_captain_owned,
        };
        let Some(home) = self.opts.host_env.get("HOME").map(PathBuf::from) else {
            return false;
        };
        let dir = dir.to_owned();
        let root = self.opts.worktrees_dir.clone();
        let backup_dir = self.opts.backups_dir.clone();
        tokio::task::spawn_blocking(move || {
            if claude_trust(&dir, &home) != TrustState::Untrusted {
                return false;
            }
            if !is_captain_owned(Path::new(&dir), &root) {
                return true;
            }
            grant_claude_trust(
                std::slice::from_ref(&dir),
                &GrantOptions {
                    home: home.clone(),
                    backup_dir,
                },
            );
            claude_trust(&dir, &home) == TrustState::Untrusted
        })
        .await
        .unwrap_or(false)
    }

    /// MCP servers that reach agents through the daemon (the connectors domain's proxy).
    pub fn plug_mcp_servers(&self, source: Arc<dyn super::agent_setup::McpServerSource>) {
        let _ = self.mcp_proxy.set(source);
    }

    pub async fn start_run(&self, req: StartRunRequest, actor: &str) -> Result<Run, CaptainError> {
        self.start_run_as(req, actor, None).await
    }

    /// `restart`: this start repeats one that stopped at the trust dialog (#173); the run it
    /// replaces becomes the new run's resumedFrom, so the chains that follow resumedFrom follow it.
    #[allow(clippy::too_many_lines)]
    async fn start_run_as(
        &self,
        req: StartRunRequest,
        actor: &str,
        restart: Option<Restart>,
    ) -> Result<Run, CaptainError> {
        let tries = restart.as_ref().map_or(1, |r| r.tries);
        let adapter_id = req
            .adapter
            .clone()
            .unwrap_or_else(|| "claude-code".to_owned());
        let adapter = self
            .adapters
            .get(&adapter_id)
            .cloned()
            .ok_or_else(|| validation(format!("unknown adapter {adapter_id}")))?;

        let mut session_ref = uuid_v4();
        let mut cwd = req.cwd.clone();
        if let Some(resume) = &req.resume {
            let prev = self.get(&resume.from)?;
            let Some(s) = prev.session_ref.clone() else {
                return Err(CaptainError::new(
                    ErrorCode::NotFound,
                    format!("run {} has no session to resume", prev.id),
                ));
            };
            // One process per session: the previous run must be over before it is reopened.
            if prev.state.is_live() {
                return Err(conflict(format!("run {} is still live", prev.id)));
            }
            session_ref = s;
            // Claude keeps sessions per project directory: a resume only finds it from there.
            if cwd.is_none() {
                cwd = Some(prev.cwd);
            }
        }
        // The worktree comes first, so a failed `git worktree add` leaves no run row behind.
        if cwd.is_none()
            && let (Some(task), Some(w)) = (&req.task_id, &self.worktrees)
        {
            cwd = Some(w.place(task).await?.path().to_owned());
        }
        let cwd = cwd.ok_or_else(|| validation("a run without a task needs a cwd"))?;

        let sandbox = self.sandbox_for(&cwd, req.role, req.trial.is_some()).await;
        let token = run_token();
        let id = Id::new(IdKind::Run).as_str().to_owned();
        let run_dir = self.sup.run_dir(&id);
        let rec = self.create(
            &CreateRunParams {
                task_id: req.task_id.clone(),
                role: req.role,
                purpose: req.purpose,
                adapter: adapter_id.clone(),
                model: req.model.clone(),
                effort: req.effort.clone(),
                cwd: cwd.clone(),
                session_ref: Some(session_ref.clone()),
                resumed_from: req
                    .resume
                    .as_ref()
                    .map(|r| r.from.clone())
                    .or_else(|| restart.as_ref().map(|r| r.of.clone())),
                run_token: token.clone(),
                // In the run's own directory, so deleting the task can remove it (§5.9).
                log_path: run_dir.join("output.log").display().to_string(),
                id: Some(id.clone()),
                trial: req.trial.clone(),
            },
            actor,
        )?;
        // Messages the run that hit the trust dialog never got wait in this run's queue from
        // birth, so its SessionStart delivers them (Mac mini, full suite, #173).
        if let Some(r) = &restart
            && !r.carry.is_empty()
        {
            lock(&self.st).queued.insert(id.clone(), r.carry.clone());
        }

        let plain_place = match (&req.task_id, &self.worktrees) {
            (Some(t), Some(w)) => w.is_plain(t).unwrap_or(false),
            _ => false,
        };
        let mut captain_env = BTreeMap::from([
            ("CAPTAIN_RUN_ID".to_owned(), id.clone()),
            ("CAPTAIN_RUN_TOKEN".to_owned(), token.clone()),
            (
                "CAPTAIN_SOCK".to_owned(),
                self.opts.socket_path.display().to_string(),
            ),
            (
                "CAPTAIN_HOME".to_owned(),
                self.opts.home.display().to_string(),
            ),
        ]);
        if let Some(t) = &req.task_id {
            captain_env.insert("CAPTAIN_TASK_ID".into(), t.clone());
        }
        // The contract test records hook payloads from real Claude; the env allowlist drops it.
        if self
            .opts
            .host_env
            .get("CAPTAIN_RECORD_FIXTURES")
            .is_some_and(|v| v == "1")
        {
            captain_env.insert("CAPTAIN_RECORD_FIXTURES".into(), "1".into());
        }
        let spec = SpawnSpec {
            run_id: id.clone(),
            role: agent_role(req.role),
            brief: req.brief.clone(),
            model: req.model.clone(),
            effort: req.effort.clone(),
            cwd: cwd.clone(),
            place: plain_place.then_some(Place::Plain),
            resume: req.resume.as_ref().map(|r| captain_adapters::Resume {
                note: r.note.clone(),
            }),
            interactive: if req.headless {
                Some(false)
            } else {
                req.interactive.then_some(true)
            },
            policy: super::agent_setup::apply(
                {
                    let p = with_role_rules(req.role, req.policy.clone());
                    if req.trial.is_some() {
                        with_trial_rules(p)
                    } else {
                        p
                    }
                },
                &super::agent_setup::AgentConfig::load(&self.opts.home),
                &self.opts.home,
                req.role,
                &token,
                self.mcp_proxy.get(),
            ),
            cap_path: self.opts.cap_path.clone(),
            sandbox,
            run_dir: run_dir.display().to_string(),
            session_ref: session_ref.clone(),
            host_env: self.opts.host_env.clone(),
            captain_env,
            agent_path: self.opts.agent_path.clone(),
        };
        let plan = match adapter.plan(&spec) {
            Ok(p) => p,
            Err(e) => {
                self.transition(
                    &id,
                    RunState::Killed,
                    Confidence::Certain,
                    "spawn_failed",
                    None,
                );
                return Err(validation(e.to_string()));
            }
        };
        {
            let mut st = lock(&self.st);
            st.plans.insert(id.clone(), plan.clone());
            if req.resume.is_none() {
                st.requests.insert(
                    id.clone(),
                    Request {
                        req: req.clone(),
                        tries,
                    },
                );
            }
        }

        // Captain in its terminal skips the gate (V2-RUST §5): the person waits on it, and its cwd
        // is the workspace, not a worktree whose trust another start is writing.
        if !(req.role == RunRole::Captain && req.interactive) {
            self.enter_gate(&id).await;
        }
        if let Some(task) = &req.task_id {
            self.trust_tree(task, &plan).await;
        }
        let result = match self.sup.start(&id, &plan).await {
            Ok(r) => {
                // Captain's terminal takes the person's keys as they come (no take-over):
                // agent messages then wait only while a line is half typed.
                if req.role == RunRole::Captain && plan.kind == LaunchKind::Pty {
                    self.sup.set_direct_input(&id, true);
                }
                r
            }
            Err(e) => {
                self.started(&id, false);
                // No process was ever created. queued → killed is the only way out of `queued`;
                // without it every restart would "interrupt" the row.
                self.transition(
                    &id,
                    RunState::Killed,
                    Confidence::Certain,
                    "spawn_failed",
                    None,
                );
                lock(&self.st).plans.remove(&id);
                return Err(e);
            }
        };
        let (pid, pid_start) = match result {
            StartResult::Started { pid, pid_start } => (pid, pid_start),
            StartResult::WorkspaceTrust { path } => {
                self.started(&id, false);
                // Never answered by keystroke. Trust is written only for Captain's own worktrees
                // (Luke, 12/14); any other directory is the person's call (spike §8).
                self.touch(&id, Some(BLOCKED_AT_TRUST.into()), None);
                self.needs_user(
                    &rec.run,
                    NeedsUser::WorkspaceTrust,
                    format!(
                        "Claude has not been trusted in {path}. Open `claude` there once and choose \"Yes, I trust this folder\", then start the run again."
                    ),
                    None,
                );
                return self.get(&id);
            }
        };
        let started = self.store.command_as("system", |c, ctx| {
            c.run_started(
                ctx,
                &StartedParams {
                    id: id.clone(),
                    pid: i64::from(pid),
                    // pty and detached children lead their own session and group.
                    pgid: i64::from(pid),
                    sid: i64::from(pid),
                    pid_start,
                    daemon_epoch: i64::try_from(self.rt.epoch()).unwrap_or(0),
                    session_ref: Some(session_ref),
                },
            )
        })?;
        self.changed(&started.run);
        let early = lock(&self.st).early_exits.remove(&id);
        if let Some(info) = early {
            self.on_exited(&id, info);
            return self.get(&id);
        }
        // Output that arrived while the row was still `queued` was not probed; look once now.
        self.on_screen_changed(&id);
        // stdin of a stream-json session takes messages at once; no need to wait.
        if plan.kind == LaunchKind::Headless {
            self.spawn_flush(&id);
        }
        self.get(&id)
    }

    /// Wait for the previous start, then hold the gate until this run is done starting.
    async fn enter_gate(&self, run_id: &str) {
        let Ok(permit) = Arc::clone(&self.gate).acquire_owned().await else {
            return;
        };
        let (tx, rx) = oneshot::channel::<bool>();
        lock(&self.st).starting.insert(run_id.to_owned(), tx);
        let gate = self.opts.start_gate;
        let settle = self.opts.start_settle;
        tokio::spawn(async move {
            tokio::select! {
                r = rx => {
                    if r == Ok(true) && !settle.is_zero() {
                        tokio::time::sleep(settle).await;
                    }
                }
                () = tokio::time::sleep(gate) => {}
            }
            drop(permit);
        });
    }

    /// The run's agent is done starting (or never will): the next spawn may go. After a
    /// `SessionStart` (`settle`) only once the settle pause has passed, since claude may still
    /// write its config then (12/17: the leader's stale copy replaced the worker's trust).
    fn started(&self, run_id: &str, settle: bool) {
        if let Some(tx) = lock(&self.st).starting.remove(run_id) {
            let _ = tx.send(settle);
        }
    }

    /// Trust every directory of the task's tree in one write, right before the spawn (§8.2), so
    /// the tree's first agent starts with all its workers' entries already in ~/.claude.json.
    async fn trust_tree(&self, task_id: &str, plan: &LaunchPlan) {
        // Only a claude in a terminal shows the dialog, and only its plan has the precondition.
        if plan.preconditions.is_empty() {
            return;
        }
        let (Some(w), Some(home)) = (&self.worktrees, self.opts.host_env.get("HOME")) else {
            return;
        };
        let dirs = match w.tree_dirs(task_id) {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!(task_id, error = %e, "tree trust not written");
                return;
            }
        };
        let home = PathBuf::from(home);
        let root = self.opts.worktrees_dir.clone();
        let backup_dir = self.opts.backups_dir.clone();
        let _ = tokio::task::spawn_blocking(move || {
            use supervisor::trust::{
                GrantOptions, TrustState, claude_trust, grant_claude_trust, is_captain_owned,
            };
            // As the precondition: only a definite "untrusted" is written.
            let missing: Vec<String> = dirs
                .into_iter()
                .filter(|d| is_captain_owned(Path::new(d), &root))
                .filter(|d| claude_trust(d, &home) == TrustState::Untrusted)
                .collect();
            if !missing.is_empty() {
                grant_claude_trust(&missing, &GrantOptions { home, backup_dir });
            }
        })
        .await;
    }

    fn needs_user(&self, run: &Run, kind: NeedsUser, detail: String, request_id: Option<String>) {
        let (name, ask_kind) = match kind {
            NeedsUser::WorkspaceTrust => ("workspace_trust", AskKind::Stuck),
            NeedsUser::MessageNotDelivered => ("message_not_delivered", AskKind::Question),
            NeedsUser::Permission => ("permission", AskKind::Permission),
        };
        if kind != NeedsUser::Permission {
            self.rt.bus.emit(&RunNeedsUser {
                run_id: run.id.clone(),
                kind: name,
                detail: detail.clone(),
            });
        }
        self.ask(&run.id, run.task_id.clone(), ask_kind, detail, request_id);
    }

    // ---- approvals ---------------------------------------------------------------------------

    /// A permission ask whose hook is still open.
    #[must_use]
    pub fn is_awaiting_approval(&self, ask_id: &str) -> bool {
        lock(&self.st).awaiting.contains(ask_id)
    }

    /// Hold a permission hook open until the person decides in Captain (§8.2). Returns the text
    /// the hook prints for the agent, or `None`: no decision in time, the person is at the
    /// terminal, or the adapter can't take decisions. Then only the agent's own dialog can answer.
    ///
    /// `gone` fires when the hook's connection closes. Claude kills the hook when the person
    /// answers No in its dialog (Mac mini, 12/15), and nothing else says so: the ask closes then.
    pub async fn await_approval(
        &self,
        run_id: &str,
        request_id: &str,
        gone: CancellationToken,
    ) -> Option<String> {
        let run = self.get(run_id).ok()?;
        let adapter = self.adapter(&run.adapter).ok()?;
        if adapter.capabilities().approvals != Approvals::Decide {
            return None;
        }
        // Whoever took over answers in the terminal; holding the hook would only delay Claude.
        if run.taken_over {
            return None;
        }
        let ask = self
            .store
            .query(|c| c.ask_open_permission(run_id, request_id))
            .ok()??;
        lock(&self.st).awaiting.insert(ask.id.clone());
        let (tx, mut rx) = mpsc::unbounded_channel::<()>();
        let watched = ask.id.clone();
        let sub = self.rt.bus.on(move |b: &Committed| {
            if b.0
                .iter()
                .any(|e| e.entity == "ask" && e.entity_id == watched)
            {
                let _ = tx.send(());
            }
        });
        let deadline = tokio::time::sleep(self.opts.approval_wait);
        tokio::pin!(deadline);
        let outcome = loop {
            tokio::select! {
                () = gone.cancelled() => {
                    if self.get_ask(&ask.id).is_some_and(|a| a.state == AskState::Open) {
                        self.dismiss(&ask.id, "the agent stopped waiting (answered in its terminal)");
                    }
                    break None;
                }
                () = &mut deadline => {
                    self.to_terminal(run_id, &ask, request_id, "Captain stopped waiting for a decision.");
                    break None;
                }
                Some(()) = rx.recv() => {
                    if let Some(now) = self.get_ask(&ask.id)
                        && now.state != AskState::Open
                    {
                        break Some(now);
                    }
                }
            }
        };
        drop(sub);
        lock(&self.st).awaiting.remove(&ask.id);
        let decided = outcome?;
        if decided.state != AskState::Answered {
            return None;
        }
        let answer = decided.answer?;
        let message = answer.strip_prefix("deny: ").map(str::to_owned);
        adapter.approval_reply(&ApprovalDecision {
            allow: answer == "allow",
            message,
        })
    }

    /// No hook can carry a decision on this ask any more, but the agent's dialog still waits:
    /// it is filed again for the same request, saying where to answer (Mac mini 12/17).
    fn to_terminal(&self, run_id: &str, ask: &Ask, request_id: &str, why: &str) {
        if self
            .get_ask(&ask.id)
            .is_none_or(|a| a.state != AskState::Open)
        {
            return;
        }
        let Ok(run) = self.get(run_id) else { return };
        if run.state.is_terminal() {
            return;
        }
        self.dismiss(
            &ask.id,
            &format!("{why} Filed again to be answered in the terminal."),
        );
        self.ask(
            run_id,
            run.task_id,
            AskKind::Permission,
            format!("{}\n\n{why} {ANSWER_IN_TERMINAL}", ask.body),
            Some(request_id.to_owned()),
        );
    }

    /// Permission asks the agent no longer waits on: answered in the terminal, or it gave up.
    fn close_stale_permissions(&self, run_id: &str, reason: &str, event: Option<&AgentEvent>) {
        // Claude shows its own dialog while the hook waits (Mac mini, 12/15), so a waited-on ask
        // can be answered there too: the call running says so. Another tool call finishing says
        // nothing about this one, so a waited-on ask stays for that.
        let (is_tool, answered): (bool, HashSet<String>) = match event {
            Some(AgentEvent::ToolCall { answers, .. }) => (
                true,
                answers.clone().unwrap_or_default().into_iter().collect(),
            ),
            _ => (false, HashSet::new()),
        };
        let open = self
            .store
            .query(|c| c.ask_open_permissions_of_run(run_id))
            .unwrap_or_default();
        for p in open {
            let waited = self.is_awaiting_approval(&p.ask.id);
            let ran_it = p.request_id.as_ref().is_some_and(|r| answered.contains(r));
            if !waited || !is_tool || ran_it {
                self.dismiss(&p.ask.id, reason);
            }
        }
        self.hand_back_after_dialog(run_id);
    }

    // ---- signals -----------------------------------------------------------------------------

    /// `capi hook <event>` → run.signal.
    pub fn ingest_hook(
        &self,
        run_id: &str,
        event: &str,
        payload: Value,
        at: Option<String>,
    ) -> Vec<AgentEvent> {
        self.ingest(
            run_id,
            &RawSignal::Hook {
                name: event.to_owned(),
                data: payload,
            },
            at,
        )
    }

    /// `capi run heartbeat`: liveness for the reaper, no state change.
    pub fn heartbeat(&self, run_id: &str, note: Option<&str>) {
        let signal = note.map_or_else(
            || "heartbeat".to_owned(),
            |n| format!("heartbeat:{}", n.chars().take(80).collect::<String>()),
        );
        self.touch(run_id, Some(signal), None);
    }

    /// One native signal (hook, stream line, screen probe) → neutral events → run state.
    #[allow(clippy::too_many_lines)]
    pub fn ingest(&self, run_id: &str, raw: &RawSignal, at: Option<String>) -> Vec<AgentEvent> {
        let at = at.unwrap_or_else(|| self.rt.clock.now_iso());
        let (source, name) = source_name(raw);
        let Ok(mut run) = self.get(run_id) else {
            tracing::warn!(run_id, source, name, "signal for unknown run dropped");
            return Vec::new();
        };
        if run.state.is_terminal() {
            return Vec::new();
        }
        // No plan: the process belongs to an earlier daemon (a spooled hook), already interrupted.
        let Some(plan) = self.plan_of(&run.id) else {
            return Vec::new();
        };
        let Ok(adapter) = self.adapter(&run.adapter) else {
            return Vec::new();
        };
        let ctx = RunContext {
            run_id: &run.id,
            state: agent_state(run.state),
            plan: &plan,
        };
        let events = adapter.translate(raw, &ctx);
        let confidence = if source == "screen" {
            Confidence::Guessed
        } else {
            Confidence::Certain
        };
        let id = run.id.clone();
        for event in &events {
            self.rt.bus.emit(&AgentEventMsg {
                run_id: id.clone(),
                ts: at.clone(),
                event: event.clone(),
            });
            if let AgentEvent::TurnEnded {
                background_work, ..
            } = event
            {
                self.note_turn_end(&id, *background_work, &at);
            }
            let signal = match event {
                AgentEvent::Blocked { kind, .. } => format!(
                    "blocked:{}",
                    serde_json::to_value(kind)
                        .ok()
                        .and_then(|v| v.as_str().map(str::to_owned))
                        .unwrap_or_default()
                ),
                _ => format!("{source}:{name}"),
            };
            let moved = state_after(run.state, event)
                .and_then(|next| self.transition(&id, next, confidence, &signal, None));
            if moved.is_none() {
                self.touch(&id, Some(signal), None);
            }
            match event {
                AgentEvent::Usage {
                    estimate,
                    cost_usd,
                    ctx_tokens,
                    ctx_window,
                    ctx_pct,
                    ..
                } => {
                    let p = UsageParams {
                        id: id.clone(),
                        cost_is_estimate: Some(*estimate),
                        cost_usd: cost_usd.map(Some),
                        ctx_tokens: ctx_tokens.and_then(|n| i64::try_from(n).ok()).map(Some),
                        ctx_window: ctx_window.and_then(|n| i64::try_from(n).ok()).map(Some),
                        ctx_pct: ctx_pct.map(Some),
                        ..UsageParams::default()
                    };
                    if let Ok(r) = self
                        .store
                        .command_as("system", |c, ctx| c.run_usage(ctx, &p))
                    {
                        self.changed(&r.run);
                    }
                }
                AgentEvent::SessionStarted { session_ref, .. } => {
                    self.started(&id, true);
                    if run.session_ref.as_deref() != Some(session_ref.as_str()) {
                        let _ = self.update(
                            &UpdateRunParams {
                                id: id.clone(),
                                session_ref: Some(Some(session_ref.clone())),
                                ..UpdateRunParams::default()
                            },
                            "system",
                        );
                    }
                }
                AgentEvent::NeedsApproval {
                    request_id, detail, ..
                } => {
                    // Taken over: await_approval returns at once, so no hook carries a decision.
                    let decides =
                        adapter.capabilities().approvals == Approvals::Decide && !run.taken_over;
                    let body = if decides {
                        detail.clone()
                    } else {
                        format!("{detail}\n\n{ANSWER_IN_TERMINAL}")
                    };
                    self.needs_user(&run, NeedsUser::Permission, body, Some(request_id.clone()));
                }
                _ => {}
            }
            if moved_on(event) {
                self.close_stale_permissions(&id, "answered in the terminal", Some(event));
            }
            match event {
                AgentEvent::Blocked {
                    kind: BlockedKind::Network,
                    detail,
                } => {
                    // No hook can answer Claude's network prompt, so the ask says where to (Mac
                    // mini 12/17). It closes as stale once the agent moves on.
                    let host = detail
                        .clone()
                        .unwrap_or_else(|| "a host outside the allowed list".to_owned());
                    self.needs_user(
                        &run,
                        NeedsUser::Permission,
                        format!(
                            "A sandboxed command needs network access to {host}, and Captain cannot approve this from here. In the terminal, ctrl+x o allows it for this session (ctrl+x y: always); or tell the agent to do without it. {ANSWER_IN_TERMINAL}"
                        ),
                        None,
                    );
                }
                AgentEvent::Blocked { .. } => {
                    if let Some(me) = self.me() {
                        let r = run.clone();
                        let cwd = plan.cwd.clone();
                        tokio::spawn(async move { me.at_trust_dialog(&r, &cwd).await });
                    }
                }
                _ => {}
            }
            let Ok(now) = self.get(&id) else { break };
            run = now;
            let session_started = matches!(event, AgentEvent::SessionStarted { .. });
            if session_started && run.state == RunState::Starting && plan.idle_at_start {
                // Launched without a first message (a resumed Captain): no turn starts, so
                // nothing else would move it out of starting before the reaper does.
                self.transition(
                    &id,
                    RunState::Idle,
                    Confidence::Certain,
                    "session_started:no_input",
                    None,
                );
                if let Ok(now) = self.get(&id) {
                    run = now;
                }
            }
            // A run launched with a brief starts working on it at once; a queued message typed
            // then found no prompt and was lost (#173). Wait for the first turn to end instead.
            let has_queued = lock(&self.st).queued.contains_key(&id);
            if session_started || (run.state == RunState::Idle && has_queued) {
                self.spawn_flush(&id);
            }
        }
        events
    }

    /// Claude shows its trust dialog. In a Captain worktree whose entry was dropped (a definite
    /// "untrusted", which the next start rewrites) the run is stopped and `on_exited` starts it
    /// again; anywhere else, or after [`MAX_TRUST_STARTS`], the person is asked.
    async fn at_trust_dialog(&self, run: &Run, cwd: &str) {
        if lock(&self.st).trust_retries.contains_key(&run.id) {
            return;
        }
        let start = lock(&self.st).requests.get(&run.id).cloned();
        let owned = supervisor::trust::is_captain_owned(Path::new(cwd), &self.opts.worktrees_dir);
        let untrusted = match self.opts.host_env.get("HOME") {
            Some(home) if owned => {
                supervisor::trust::claude_trust(cwd, Path::new(home))
                    == supervisor::trust::TrustState::Untrusted
            }
            _ => false,
        };
        let retry = start.filter(|s| s.tries < MAX_TRUST_STARTS && untrusted);
        let Some(start) = retry else {
            self.needs_user(
                run,
                NeedsUser::WorkspaceTrust,
                format!(
                    "Claude is showing its workspace trust dialog in {cwd}. Captain does not answer it; take over the terminal and choose, or stop the run."
                ),
                None,
            );
            return;
        };
        {
            let mut st = lock(&self.st);
            if st.trust_retries.contains_key(&run.id) {
                return;
            }
            st.trust_retries.insert(run.id.clone(), start);
        }
        tracing::warn!(
            run_id = run.id,
            cwd,
            "run stopped at the trust dialog of its worktree; starting it again"
        );
        self.sup
            .stop(
                &run.id,
                supervisor::StopOptions {
                    force: true,
                    ..supervisor::StopOptions::default()
                },
            )
            .await;
    }

    /// The new start of a run stopped at the trust dialog: it carries on what the stopped run was
    /// given, its queued messages and (a leader) the asks routed to it.
    async fn restart_after_trust(&self, run: Run, start: Request, queued: Vec<Queued>) {
        let carried = queued.len();
        let restart = Restart {
            tries: start.tries + 1,
            of: run.id.clone(),
            carry: queued,
        };
        match Box::pin(self.start_run_as(start.req, "system", Some(restart))).await {
            Ok(fresh) => {
                tracing::info!(
                    from = run.id,
                    to = fresh.id,
                    "run started again after the trust dialog"
                );
                if run.role == RunRole::Leader {
                    self.reroute_leader(&run.id, &fresh.id);
                }
            }
            Err(e) => {
                if run.role == RunRole::Leader {
                    self.reroute_from_leader(&run.id);
                }
                let lost = if carried == 0 {
                    String::new()
                } else {
                    format!(" {carried} message(s) sent to it were not delivered.")
                };
                self.ask(
                    &run.id,
                    run.task_id.clone(),
                    AskKind::Stuck,
                    format!(
                        "Run {} stopped at Claude's trust dialog, and starting it again failed: {}. Start it again.{lost}",
                        run.id, e.body.message
                    ),
                    None,
                );
            }
        }
    }

    /// Probe the screen of runs that have not started a session yet: that is where dialogs appear.
    pub fn on_screen_changed(&self, run_id: &str) {
        self.note_output(run_id);
        if !lock(&self.st).probing.insert(run_id.to_owned()) {
            return;
        }
        let starting = self
            .get(run_id)
            .is_ok_and(|r| r.state == RunState::Starting);
        if !starting {
            lock(&self.st).probing.remove(run_id);
            return;
        }
        let Some(me) = self.me() else { return };
        let id = run_id.to_owned();
        let delay = self.opts.probe_delay;
        tokio::spawn(async move {
            tokio::time::sleep(delay).await;
            // Output from here on schedules its own probe.
            lock(&me.st).probing.remove(&id);
            if let Some(probe) = me.sup.probe(&id) {
                me.ingest(&id, &RawSignal::Screen(probe), None);
            }
        });
    }

    fn note_output(&self, run_id: &str) {
        let at = self.rt.clock.now_ms();
        {
            let mut st = lock(&self.st);
            if let Some(prev) = st.last_output.get_mut(run_id)
                && at - prev.1 < 5000
            {
                prev.0 = at;
                return;
            }
            st.last_output.insert(run_id.to_owned(), (at, at));
        }
        self.touch(run_id, None, Some(crate::clock::iso_from_ms(at)));
    }

    /// Whether the last turn ended with background work still running (§6.1). Kept in the run
    /// directory, not in memory, because the reader is the next daemon, after a crash.
    fn note_turn_end(&self, run_id: &str, background_work: bool, at: &str) {
        let file = self.sup.run_dir(run_id).join(TURN_FILE);
        let body = serde_json::json!({ "backgroundWork": background_work, "at": at }).to_string();
        // tmp + rename: a crash mid-write must not leave half a file the next daemon can't read.
        let tmp = file.with_extension("json.tmp");
        if let Err(e) = std::fs::write(&tmp, body).and_then(|()| std::fs::rename(&tmp, &file)) {
            tracing::warn!(run_id, error = %e, "turn state not recorded");
        }
    }

    fn had_background_work(&self, run_id: &str) -> bool {
        std::fs::read_to_string(self.sup.run_dir(run_id).join(TURN_FILE))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|v| v.get("backgroundWork").and_then(Value::as_bool))
            .unwrap_or(false)
    }

    // ---- exit --------------------------------------------------------------------------------

    pub fn on_exited(&self, run_id: &str, info: ExitInfo) {
        // Died before start_run recorded the spawn: queued → exited is not a legal step.
        let queued_row = self.get(run_id).is_ok_and(|r| r.state == RunState::Queued);
        {
            let mut st = lock(&self.st);
            if st.plans.contains_key(run_id) && queued_row {
                st.early_exits.insert(run_id.to_owned(), info);
                return;
            }
        }
        self.started(run_id, false);
        let (resuming, queued, retry, finished) = {
            let mut st = lock(&self.st);
            st.last_output.remove(run_id);
            st.probing.remove(run_id);
            st.plans.remove(run_id);
            st.requests.remove(run_id);
            (
                st.resuming.remove(run_id),
                st.queued.remove(run_id).unwrap_or_default(),
                st.trust_retries.remove(run_id),
                st.finishing.remove(run_id),
            )
        };
        if let Ok(run) = self.get(run_id)
            && let Ok(a) = self.adapter(&run.adapter)
        {
            a.forget(run_id);
        }
        // A planned stop (SIGTERM, `capi daemon restart`, an upgrade) must be no lossier than a
        // crash (§7.5): the row stays as it was, so the next daemon's reconcile marks it
        // interrupted and resumes it. Ended here as `killed`, nothing ever did (#246). A run that
        // was being stopped because its work is done ends normally.
        if lock(&self.st).shutdown_stops.remove(run_id) && !finished {
            tracing::info!(run_id, "run left for the next daemon to resume");
            return;
        }
        self.close_stale_permissions(run_id, "the run ended", None);
        // "This run is stuck" means nothing once it has ended; left open it would sit in Needs
        // you for good (#149). Nor does a message it could not be given (12/17).
        let stale: Vec<Ask> =
            self.store
                .query(|c| {
                    let mut v = c.ask_open_stuck_of_run(run_id)?;
                    v.extend(c.ask_open_of_run(run_id)?.into_iter().filter(|a| {
                        a.kind == AskKind::Question && a.body.starts_with(NOT_DELIVERED)
                    }));
                    Ok(v)
                })
                .unwrap_or_default();
        for a in stale {
            self.dismiss(&a.id, "the run ended");
        }
        // A leader started again keeps its asks: restart_after_trust moves them to the new run.
        if retry.is_none() {
            self.reroute_from_leader(run_id);
        }
        // A long-lived headless run exits 1 after its stdin closes; that is a normal end.
        let to = if info.stopped_by_us && !finished {
            RunState::Killed
        } else {
            RunState::Exited
        };
        // The reason stays on the run row and in run.ended (12/17: "killed (exit 143)", no why).
        let signal = if retry.is_none() {
            "process:exit"
        } else {
            RESTARTED_AT_TRUST
        };
        self.transition(
            run_id,
            to,
            Confidence::Certain,
            signal,
            Some(info.exit_code.map(i64::from)),
        );
        let Some(me) = self.me() else { return };
        if let Some((deadline, brief)) = resuming
            && !info.stopped_by_us
            && self.rt.clock.now_ms() < deadline
            && let Ok(run) = self.get(run_id)
        {
            let me = Arc::clone(&me);
            tokio::spawn(async move { me.resume_failed(run, brief).await });
        }
        if let Some(start) = retry
            && let Ok(run) = self.get(run_id)
        {
            tokio::spawn(async move { me.restart_after_trust(run, start, queued).await });
        }
    }

    // ---- messages ----------------------------------------------------------------------------

    pub async fn send_to_run(
        &self,
        r: &str,
        text: &str,
        origin: Origin,
    ) -> Result<SendOutcome, CaptainError> {
        let run = self.get(r)?;
        if !run.state.is_live() && run.state != RunState::Queued {
            return Err(conflict(format!("run {} is {}", run.id, run.state)));
        }
        let msg_id = uuid_v4();
        tracing::info!(run_id = run.id, ?origin, msg_id, "send");
        let headless_starting = run.state == RunState::Starting
            && self
                .plan_of(&run.id)
                .is_some_and(|p| p.kind == LaunchKind::Headless);
        if matches!(run.state, RunState::Queued | RunState::Starting) && !headless_starting {
            // No session yet, so no inbox; delivered once SessionStart arrives.
            lock(&self.st)
                .queued
                .entry(run.id.clone())
                .or_default()
                .push(Queued {
                    text: text.to_owned(),
                    msg_id,
                    origin,
                });
            return Ok(SendOutcome::Queued);
        }
        Ok(self.deliver(&run, text, &msg_id, origin).await)
    }

    /// Interrupt a headless run's turn: Claude ends it with a result that carries the session's
    /// cost so far, which a plain stop (stdin closed) never reports. True when the interrupt
    /// was delivered.
    pub async fn interrupt_run(&self, r: &str) -> Result<bool, CaptainError> {
        let run = self.get(r)?;
        let (adapter, Some(plan)) = (self.adapter(&run.adapter)?, self.plan_of(&run.id)) else {
            return Ok(false);
        };
        let ctx = RunContext {
            run_id: &run.id,
            state: agent_state(run.state),
            plan: &plan,
        };
        let Some(action) = adapter.interrupt(&ctx) else {
            return Ok(false);
        };
        let at_prompt = |s: &ScreenProbe| adapter.is_at_input_prompt(s);
        Ok(self.sup.deliver(&run.id, &action, &at_prompt).await == DeliverResult::Delivered)
    }

    /// Only the person's own messages may reach the agent as the person (#132): the adapter types
    /// them into the terminal. Everything else goes where the agent sees it as relayed, and never
    /// falls back to typing, which would let Captain or another agent speak as the person.
    async fn deliver(&self, run: &Run, text: &str, msg_id: &str, origin: Origin) -> SendOutcome {
        let (Ok(adapter), Some(plan)) = (self.adapter(&run.adapter), self.plan_of(&run.id)) else {
            return SendOutcome::AskedUser;
        };
        let from = if origin == Origin::User {
            MessageSource::User
        } else {
            MessageSource::Relay
        };
        let ctx = RunContext {
            run_id: &run.id,
            state: agent_state(run.state),
            plan: &plan,
        };
        let actions = adapter.send(&ctx, text, msg_id, from).unwrap_or_default();
        let at_prompt = |s: &ScreenProbe| adapter.is_at_input_prompt(s);
        for action in &actions {
            if self.sup.deliver(&run.id, action, &at_prompt).await == DeliverResult::Delivered {
                tracing::info!(run_id = run.id, msg_id, "delivered");
                return SendOutcome::Delivered;
            }
        }
        let short: String = text.chars().take(200).collect();
        self.needs_user(
            run,
            NeedsUser::MessageNotDelivered,
            format!("{NOT_DELIVERED} (the agent was not at an empty prompt): {short}"),
            None,
        );
        SendOutcome::AskedUser
    }

    fn spawn_flush(&self, run_id: &str) {
        if let Some(me) = self.me() {
            let id = run_id.to_owned();
            tokio::spawn(async move { me.flush_queued(&id).await });
        }
    }

    async fn flush_queued(&self, run_id: &str) {
        let q = {
            let mut st = lock(&self.st);
            let Some(q) = st.queued.get(run_id) else {
                return;
            };
            let Ok(now) = self.get(run_id) else { return };
            // Only the person's messages are typed, so only they need the empty prompt.
            let typed = st
                .plans
                .get(run_id)
                .is_some_and(|p| p.kind != LaunchKind::Headless)
                && q.iter().any(|m| m.origin == Origin::User);
            if typed && now.state == RunState::Starting {
                return;
            }
            st.queued.remove(run_id).unwrap_or_default()
        };
        for m in q {
            let Ok(run) = self.get(run_id) else { return };
            if !run.state.is_live() {
                return;
            }
            self.deliver(&run, &m.text, &m.msg_id, m.origin).await;
        }
    }

    // ---- stop --------------------------------------------------------------------------------

    /// `finished`: the daemon ends a run whose work is done, so it reads as a normal end.
    pub async fn stop_run(&self, r: &str, opts: StopOptions) -> Result<Run, CaptainError> {
        let run = self.get(r)?;
        if run.state == RunState::Queued {
            self.transition(
                &run.id,
                RunState::Killed,
                Confidence::Certain,
                "user:stop",
                None,
            );
            return self.get(&run.id);
        }
        if run.state.is_terminal() {
            return Ok(run);
        }
        if opts.finished {
            lock(&self.st).finishing.insert(run.id.clone());
        }
        let adapter = self.adapter(&run.adapter)?;
        let exit_actions = self.plan_of(&run.id).map_or_else(Vec::new, |plan| {
            adapter.exit(&RunContext {
                run_id: &run.id,
                state: agent_state(run.state),
                plan: &plan,
            })
        });
        let at_prompt = |s: &ScreenProbe| adapter.is_at_input_prompt(s);
        self.sup
            .stop(
                &run.id,
                supervisor::StopOptions {
                    force: opts.force,
                    exit_actions,
                    at_prompt: Some(&at_prompt),
                },
            )
            .await;
        self.get(&run.id)
    }

    // ---- reaper and recovery -----------------------------------------------------------------

    /// Daemon shutdown: every run goes, but as a crash would take it (§7.5, #246).
    pub async fn stop_for_shutdown(&self) {
        lock(&self.st).shutdown_stops.extend(self.sup.active());
        self.sup.stop_all().await;
    }

    /// One reaper round (§6.3): `working` silent too long, or `starting` too long → `stuck`
    /// (guessed) and a `stuck` ask. A later hook signal moves the run on again.
    pub fn reap(&self) -> Vec<String> {
        let limits = self.opts.reaper;
        let active = self
            .store
            .query(captain_core::Core::runs_active)
            .unwrap_or_default();
        let outputs: HashMap<String, i64> = lock(&self.st)
            .last_output
            .iter()
            .map(|(k, v)| (k.clone(), v.0))
            .collect();
        let stuck: Vec<RunRecord> = stuck_runs(&active, self.rt.clock.now_ms(), limits, |id| {
            outputs.get(id).copied()
        })
        .into_iter()
        .cloned()
        .collect();
        let mut out = Vec::new();
        for r in stuck {
            let id = r.run.id.clone();
            if self
                .transition(
                    &id,
                    RunState::Stuck,
                    Confidence::Guessed,
                    "reaper:silent",
                    None,
                )
                .is_none()
            {
                continue;
            }
            let starting = r.run.state == RunState::Starting;
            let ms = if starting {
                limits.starting_ms
            } else {
                limits.silent_ms
            };
            let mins = (ms + 30_000) / 60_000;
            let body = if starting {
                format!(
                    "Run {id} has not started its session after {} min; its terminal may show a dialog. Take over the terminal to look, or stop it.",
                    mins.max(1)
                )
            } else {
                format!(
                    "Run {id} has shown no activity (no hook signal, no terminal output) for {mins} min. Look at its terminal, send it a message, or stop it."
                )
            };
            self.ask(&id, r.run.task_id.clone(), AskKind::Stuck, body, None);
            tracing::warn!(run_id = id, was = %r.run.state, "run looks stuck");
            out.push(id);
        }
        out
    }

    /// Resume what a daemon crash interrupted (§7.5): every run whose adapter can resume gets a
    /// new run on the same session. Lossless only if it was idle with nothing in the background;
    /// any other state resumes with an `interrupted` ask. Archived tasks stay down.
    #[allow(clippy::too_many_lines)]
    pub async fn recover(
        &self,
        items: Vec<InterruptedRun>,
        killed_children: &HashSet<String>,
    ) -> RecoveryReport {
        let mut report = RecoveryReport::default();
        for InterruptedRun { run: rec, was } in items {
            let run = rec.run;
            let ask = |body: String| {
                self.ask(
                    &run.id,
                    run.task_id.clone(),
                    AskKind::Interrupted,
                    body,
                    None,
                );
                // Not resumed: what waited on this leader goes to the person.
                if run.role == RunRole::Leader {
                    self.reroute_from_leader(&run.id);
                }
            };
            // The process that asked is gone, so nobody can act on an answer (Mac mini 12/16).
            self.close_stale_permissions(
                &run.id,
                "its run was interrupted by a Captain restart",
                None,
            );
            let task = run
                .task_id
                .as_ref()
                .and_then(|t| self.store.query(|c| c.task_get(t)).ok())
                .map(|g| g.task.task);
            if task.as_ref().is_some_and(|t| t.archived_at.is_some()) {
                continue;
            }
            // A trial variant is not resumed: its turn was cut, so its numbers would not compare
            // with the other variants'. The trials domain ends it as failed (§21.2). A verifier's
            // panel (who answered, what the worktree looked like) is the verify domain's: it
            // finishes or restarts the verification itself (#245); resumed here, the verifier's
            // verdict would reach no panel.
            if run.trial_id.is_some() || run.role == RunRole::Verifier {
                continue;
            }
            let resumable = self
                .adapters
                .get(&run.adapter)
                .is_some_and(|a| a.capabilities().resume);
            if run.session_ref.is_none() || !resumable {
                ask(format!(
                    "Run {} was {was} when Captain stopped and cannot be resumed. Start it again.",
                    run.id
                ));
                report.asked.push(run.id.clone());
                continue;
            }
            // Idle is lossless only if nothing ran on in the background (Mac mini, 12/15).
            let background = self.had_background_work(&run.id) || killed_children.contains(&run.id);
            let lossless = was == RunState::Idle && !background;
            let brief = task
                .as_ref()
                .map(|t| task_brief(&t.title, &t.brief, &t.acceptance))
                .unwrap_or_default();
            let note = if lossless {
                RESUME_NOTE_LOSSLESS
            } else if was == RunState::Idle {
                RESUME_NOTE_BACKGROUND
            } else {
                RESUME_NOTE_LOSSY
            };
            let req = StartRunRequest {
                task_id: run.task_id.clone(),
                role: run.role,
                purpose: run.purpose,
                brief: brief.clone(),
                model: run.model.clone(),
                effort: run.effort.clone(),
                // A trial variant lives in its own worktree, not the task's place.
                cwd: run.trial_id.is_some().then(|| run.cwd.clone()),
                policy: None,
                adapter: None,
                resume: Some(crate::run_control::Resume {
                    from: run.id.clone(),
                    note: Some(note.to_owned()),
                }),
                interactive: false,
                headless: run.trial_id.is_some(),
                trial: run_trial(run.trial_id.as_ref(), run.variant),
            };
            match self.start_run(req, "system").await {
                Ok(next) => {
                    if next.state == RunState::Exited {
                        // Gone before start_run even returned: the session could not be opened.
                        self.resume_failed(next.clone(), brief).await;
                    } else {
                        let deadline = self.rt.clock.now_ms() + self.opts.resume_grace_ms;
                        lock(&self.st)
                            .resuming
                            .insert(next.id.clone(), (deadline, brief));
                    }
                    report.resumed.push(next.id.clone());
                    if run.role == RunRole::Leader {
                        self.reroute_leader(&run.id, &next.id);
                    }
                    if !lossless {
                        ask(if was == RunState::Idle {
                            format!(
                                "Run {} was idle with background work running when Captain stopped. Its session was resumed as {}; the background processes are gone.",
                                run.id, next.id
                            )
                        } else {
                            format!(
                                "Run {} was {was} when Captain stopped. Its session was resumed as {}, but the step in progress may not have finished.",
                                run.id, next.id
                            )
                        });
                        report.lossy.push(next.id.clone());
                    }
                    tracing::info!(from = run.id, to = next.id, %was, "run resumed after daemon restart");
                }
                Err(e) => {
                    ask(format!(
                        "Run {} was {was} when Captain stopped; resuming it failed. Start it again.",
                        run.id
                    ));
                    report.asked.push(run.id.clone());
                    tracing::error!(run_id = run.id, error = %e, "resume failed");
                }
            }
        }
        report
    }

    /// The session could not be resumed (gone, corrupt): start fresh from the brief, and say so.
    async fn resume_failed(&self, run: Run, brief: String) {
        tracing::warn!(
            run_id = run.id,
            "resumed run exited at once; starting a fresh session"
        );
        let req = StartRunRequest {
            task_id: run.task_id.clone(),
            role: run.role,
            purpose: run.purpose,
            brief,
            model: run.model.clone(),
            effort: run.effort.clone(),
            cwd: Some(run.cwd.clone()),
            policy: None,
            adapter: None,
            resume: None,
            interactive: false,
            headless: run.trial_id.is_some(),
            trial: run_trial(run.trial_id.as_ref(), run.variant),
        };
        match Box::pin(self.start_run(req, "system")).await {
            Ok(fresh) => self.ask(
                &fresh.id,
                run.task_id.clone(),
                AskKind::Interrupted,
                format!("Run {} could not resume its session, so {} started a fresh one from the task brief. Earlier conversation is not in its context.", run.id, fresh.id),
                None,
            ),
            Err(e) => {
                self.ask(
                    &run.id,
                    run.task_id.clone(),
                    AskKind::Interrupted,
                    format!("Run {} could not resume its session, and a fresh start failed too. Start it again.", run.id),
                    None,
                );
                tracing::error!(error = %e, "fresh start after failed resume failed");
            }
        }
    }

    /// Runs the DB still calls live all belong to an earlier daemon (§7.3): this one has spawned
    /// nothing yet. Whatever survives is killed (pid and start time checked) and the run is
    /// marked `interrupted`; what happens next is [`Runs::recover`]'s call.
    #[allow(clippy::similar_names)]
    pub async fn interrupt_previous_runs(&self) -> Vec<InterruptedRun> {
        let mut out = Vec::new();
        let active = self
            .store
            .query(captain_core::Core::runs_active)
            .unwrap_or_default();
        for rec in active {
            let id = rec.run.id.clone();
            if rec.run.state == RunState::Queued {
                // Never spawned (the daemon stopped between the row and the spawn).
                self.transition(
                    &id,
                    RunState::Killed,
                    Confidence::Certain,
                    "reconciler:never_started",
                    None,
                );
                tracing::warn!(run_id = id, "queued run dropped at daemon restart");
                continue;
            }
            if let (Some(pid), Some(start)) = (rec.pid, rec.pid_start.clone()) {
                let pid = i32::try_from(pid).unwrap_or(0);
                let pgid = rec.pgid.and_then(|g| i32::try_from(g).ok()).unwrap_or(pid);
                let proc = supervisor::proc_tree::ProcRef { pid, start };
                match self.ownership(&id, &proc).await {
                    supervisor::proc_tree::Ownership::Ours => {
                        supervisor::proc_tree::signal_group(
                            pgid,
                            nix::sys::signal::Signal::SIGTERM,
                        );
                        supervisor::proc_tree::kill_recorded(
                            &[proc],
                            self.opts.grace,
                            supervisor::proc_tree::list_processes,
                        )
                        .await;
                    }
                    supervisor::proc_tree::Ownership::Foreign => {
                        tracing::warn!(
                            run_id = id,
                            pid,
                            "recorded process is not this home's run (a copied database?); left alone"
                        );
                    }
                    supervisor::proc_tree::Ownership::Gone => {}
                }
            }
            if let Some(after) = self.transition(
                &id,
                RunState::Interrupted,
                Confidence::Certain,
                "reconciler:daemon_restart",
                None,
            ) {
                tracing::warn!(run_id = id, was = %rec.run.state, "run interrupted by daemon restart");
                out.push(InterruptedRun {
                    run: after,
                    was: rec.run.state,
                });
            }
        }
        out
    }

    /// Whether a recorded process is this home's run `run_id` (see `owned_by_run_dir`).
    async fn ownership(
        &self,
        run_id: &str,
        proc: &supervisor::proc_tree::ProcRef,
    ) -> supervisor::proc_tree::Ownership {
        let proc = proc.clone();
        let run_dir = self.opts.runs_dir.join(run_id);
        tokio::task::spawn_blocking(move || {
            let rows = supervisor::proc_tree::list_processes().unwrap_or_default();
            supervisor::proc_tree::owned_by_run_dir(
                &proc,
                &run_dir,
                &rows,
                supervisor::proc_tree::command_line,
            )
        })
        .await
        .unwrap_or(supervisor::proc_tree::Ownership::Foreign)
    }

    /// Startup cleanup without the DB (§7.3 step 3): a proc.json left in a run directory belongs
    /// to a previous daemon. Whatever of it is still alive is killed. Returns the runs whose
    /// recorded children (not only the root) were still running.
    pub async fn reap_orphans(&self) -> (usize, HashSet<String>) {
        let Ok(entries) = std::fs::read_dir(&self.opts.runs_dir) else {
            return (0, HashSet::new());
        };
        let mut count = 0;
        let mut with_children = HashSet::new();
        for e in entries.filter_map(Result::ok) {
            let path = e.path().join("proc.json");
            let Some(rec) = supervisor::proc_tree::read_proc_record(&path) else {
                continue;
            };
            // A live root that is not this run's means runs/ was copied from another home: its
            // whole tree belongs to that install. A dead root leaves only true orphans behind.
            let owner = self.ownership(&rec.run_id, &rec.root).await;
            if owner == supervisor::proc_tree::Ownership::Foreign {
                tracing::warn!(
                    run_id = rec.run_id,
                    pid = rec.root.pid,
                    "proc.json names another home's live run (a copied runs directory?); left alone"
                );
                let _ = std::fs::remove_file(&path);
                continue;
            }
            if owner == supervisor::proc_tree::Ownership::Ours {
                // The record's tree is up to 30 s old: the group catches what started since.
                supervisor::proc_tree::signal_group(rec.pgid, nix::sys::signal::Signal::SIGTERM);
            }
            let mut refs = vec![rec.root.clone()];
            refs.extend(rec.tree.iter().cloned());
            let killed = supervisor::proc_tree::kill_recorded(
                &refs,
                self.opts.grace,
                supervisor::proc_tree::list_processes,
            )
            .await;
            if !killed.is_empty() {
                tracing::warn!(run_id = rec.run_id, pids = ?killed, "killed orphaned run processes");
            }
            if killed.iter().any(|p| *p != rec.root.pid) {
                with_children.insert(rec.run_id.clone());
            }
            count += 1;
            let _ = std::fs::remove_file(&path);
        }
        (count, with_children)
    }

    /// Startup (§7.2 step 4): spooled hooks, then orphans, then runs the DB still calls live.
    /// Those are resumed unless the daemon is in safe mode, where each gets an ask instead.
    /// Captain's run is the Captain domain's to resume.
    pub async fn reconcile(&self) -> Value {
        let spooled = super::spool::take_spool(&self.opts.spool_dir);
        let replayed = spooled.len();
        for l in spooled {
            self.ingest_hook(&l.run_id, &l.event, l.payload, Some(l.at));
        }
        let (orphans, killed_children) = self.reap_orphans().await;
        let interrupted: Vec<InterruptedRun> = self
            .interrupt_previous_runs()
            .await
            .into_iter()
            .filter(|i| i.run.run.role != RunRole::Captain)
            .collect();
        let n = interrupted.len();
        let recovery = if self.opts.safe_mode {
            let mut report = RecoveryReport::default();
            for InterruptedRun { run, was } in interrupted {
                self.ask(
                    &run.run.id,
                    run.run.task_id.clone(),
                    AskKind::Interrupted,
                    format!("Run {} was {was} when Captain stopped. Captain is in safe mode after repeated crashes and resumed nothing; restart it with `capi daemon restart` once the cause is fixed.", run.run.id),
                    None,
                );
                report.asked.push(run.run.id);
            }
            report
        } else {
            self.recover(interrupted, &killed_children).await
        };
        let out = serde_json::json!({
            "spooledSignals": replayed,
            "orphanedProcs": orphans,
            "interruptedRuns": n,
            "recovery": recovery,
        });
        tracing::info!(report = %out, "reconciled");
        out
    }

    /// `run.log`: path of a run's output log.
    pub fn log_path(&self, r: &str) -> Result<PathBuf, CaptainError> {
        Ok(PathBuf::from(self.record(r)?.log_path))
    }

    /// The purpose of a run started again in its place (a resumed plan check is still one).
    #[must_use]
    pub fn purpose_of(run: &Run) -> Option<RunPurpose> {
        run.purpose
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
