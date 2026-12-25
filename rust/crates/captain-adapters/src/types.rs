//! The adapter interface (TECH_DESIGN §8.1, revised after the M0 spike, docs/spikes/M0.md §11).
//! Adapters only translate: how to launch, how to
//! encode a message, how to read signals. The daemon's supervisor owns the processes and must
//! uphold these rules for every adapter:
//!
//! - One live process per `session_ref`. Claude lets two processes resume the same session
//!   silently, and both then write the transcript; the supervisor is the only lock.
//! - Spawn with exactly `LaunchPlan::env`. Never inherit the daemon's environment: inherited
//!   `CLAUDE_CODE_*` variables change the agent's behaviour.
//! - Satisfy every precondition before spawning, or raise an ask instead of spawning.
//! - A long-lived headless run that exits with code 1 after its stdin was closed ended normally.
//! - Use the per-run inbox path from the plan; never scan the agent's own socket registry.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};
use serde_json::Value;

mod check_call;
mod posting;
mod question;
mod session;
mod step;
mod tool_talk;

pub use check_call::{CheckCall, CheckEnd};
pub use posting::{Post, Posting};
pub use question::{Answer, NoAnswer, Question, QuestionPlan};
pub use session::{
    ClosingReply, ContextKind, ContextPart, QUESTIONS_NOT_ASKED, SessionCommand, SessionContext,
    SessionStep, StepKind, StepTokens,
};
pub use step::ToolStep;
pub use tool_talk::ToolTalk;

/// An agent role. The protocol's `Role` adds the non-agent callers (user, external).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AgentRole {
    Captain,
    Leader,
    Worker,
    Verifier,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RunState {
    Queued,
    Starting,
    Working,
    Idle,
    WaitingPermission,
    Errored,
    Stuck,
    Exited,
    Killed,
    Interrupted,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Origin {
    User,
    Agent,
    System,
    CaptainSay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum PermissionMode {
    Default,
    AcceptEdits,
    DontAsk,
    Plan,
    /// A classifier approves or blocks what no rule covers; a block goes back to the agent.
    Auto,
}

impl PermissionMode {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::AcceptEdits => "acceptEdits",
            Self::DontAsk => "dontAsk",
            Self::Plan => "plan",
            Self::Auto => "auto",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReplyLanguage {
    Zh,
    En,
}

/// Which tools of an MCP server run without asking.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum AutoApprove {
    /// `true`: every tool.
    All(bool),
    Tools(Vec<String>),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunPolicy {
    /// The tools that exist for the agent at all (`--tools`); `None` = adapter default.
    pub allowed_tools: Option<Vec<String>>,
    pub disallowed_tools: Option<Vec<String>>,
    /// Permission rules that need no approval (`--allowedTools`), e.g. `Read`, `Bash(capi:*)`.
    pub allow_rules: Option<Vec<String>>,
    pub deny_rules: Option<Vec<String>>,
    pub permission_mode: Option<PermissionMode>,
    /// `Some(false)`: a sandboxed Bash command that fails is never retried outside the sandbox.
    pub sandbox_escape: Option<bool>,
    /// `Some(false)`: a sandboxed Bash command still needs an allow rule (a leader's lock).
    pub sandbox_auto_allow: Option<bool>,
    /// Less than the full sandbox, for a worker that Claude's auto mode judges. `None`: all of it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confine: Option<Confine>,
    /// The cwd and its git directory are read-only (a leader).
    pub read_only_cwd: Option<bool>,
    /// Sandboxed commands may listen on localhost ports (workers, verifiers).
    pub local_binding: Option<bool>,
    pub append_prompt: Option<String>,
    pub reply_language: Option<ReplyLanguage>,
    /// Load none of the person's own MCP servers. Only an explicit `false` lets them in.
    pub no_user_mcp: Option<bool>,
    /// MCP servers for this run, secrets filled in. Written to a file only this run reads.
    pub mcp_servers: Option<serde_json::Map<String, Value>>,
    pub mcp_auto_approve: Option<BTreeMap<String, AutoApprove>>,
    /// Load `~/.claude/settings.json` (hooks, plugins, skills). Off unless `Some(true)`.
    pub load_user_settings: Option<bool>,
    /// The person's claude.ai connectors load. `None`: Captain only.
    pub claude_ai_connectors: Option<bool>,
    /// The person's MCP tools go through `capi hook PreToolUse --user-mcp`: lookups run, writes
    /// are refused. For roles that never ask, where Claude would refuse every one of them.
    pub gate_user_mcp: Option<bool>,
    /// Web and MCP calls that only read run without asking, whatever the mode (`capi hook
    /// PreToolUse --mcp-reads`, or `--user-mcp` for a gated role).
    pub allow_reads: Option<bool>,
    /// The only directory Write and Edit may change (`capi hook PreToolUse --writes-only`).
    pub writes_only_in: Option<String>,
    pub max_budget_usd: Option<f64>,
    pub max_turns: Option<u32>,
}

/// What is left of the sandbox. In all of them, Captain's own secrets stay closed to the file tools.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Confine {
    /// Any file and any host, but for the person's own settings, their keys and Captain's files.
    Personal,
    /// Any file, host and sign-in, but no writes to the run's directory and its repository: a role
    /// that gives the work to others.
    ReadOnly,
    /// Nothing: no sandbox.
    Nothing,
}

/// What the agent sandbox must allow and deny (§22.2).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SandboxSpec {
    pub captain_home: String,
    /// The daemon socket: the one Unix socket an agent may connect to.
    pub socket_path: String,
    pub user_home: String,
    /// `$CLAUDE_CONFIG_DIR` when set: Claude's config moved out of `user_home`, as unwritable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub claude_config_dir: Option<String>,
    /// The repository's common git directory: writable, its hooks and config not.
    pub git_common_dir: Option<String>,
    /// Git directories of local origins the run pushes to.
    pub push_dirs: Option<Vec<String>>,
    pub allowed_domains: Vec<String>,
    pub secret_files: Option<Vec<String>>,
    pub allow_escape: Option<bool>,
    pub auto_allow: Option<bool>,
    pub read_only_dirs: Option<Vec<String>>,
    pub allow_local_binding: Option<bool>,
    pub ssh_agent_socket: Option<String>,
    /// [`RunPolicy::confine`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub confine: Option<Confine>,
    /// [`SpawnSpec::tmp_dir`], resolved: those beside it are other runs'.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmp_dir: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    Git,
    Plain,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Resume {
    pub note: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpawnSpec {
    pub run_id: String,
    pub role: AgentRole,
    /// First message. Empty: none, the agent waits for one.
    pub brief: String,
    pub model: String,
    pub effort: Option<String>,
    pub cwd: String,
    pub place: Option<Place>,
    /// Continue `session_ref` instead of starting it.
    pub resume: Option<Resume>,
    /// `Some(true)`: an interactive terminal for a role that would otherwise run headless;
    /// `Some(false)`: headless for a role that would otherwise get a terminal (trial variants).
    pub interactive: Option<bool>,
    pub policy: RunPolicy,
    /// The `capi` binary hooks call (same build as the daemon).
    pub cap_path: String,
    /// `None`: no sandbox (the fake agent in tests, `CAPTAIN_SANDBOX=0`).
    pub sandbox: Option<SandboxSpec>,
    /// Where the adapter may write per-run files (settings, inbox socket).
    pub run_dir: String,
    /// The run's own temporary directory. `None`: the agent's default, shared with every session.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tmp_dir: Option<String>,
    pub session_ref: String,
    /// The daemon's environment; only an allow-list is copied.
    pub host_env: BTreeMap<String, String>,
    /// `CAPTAIN_RUN_ID`, `CAPTAIN_RUN_TOKEN`, `CAPTAIN_SOCK`…, added as is.
    pub captain_env: BTreeMap<String, String>,
    pub agent_path: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LaunchKind {
    /// Interactive TUI in a pty.
    Pty,
    /// Pipes + structured stream.
    Headless,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SetupFile {
    pub path: String,
    pub content: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Precondition {
    /// Claude shows a trust dialog for every new directory; its default choice exits.
    WorkspaceTrust { path: String },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchPlan {
    pub kind: LaunchKind,
    pub file: String,
    pub args: Vec<String>,
    /// The complete environment. Not merged over the daemon's.
    pub env: BTreeMap<String, String>,
    pub cwd: String,
    pub session_ref: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub inbox_path: Option<String>,
    /// Launched without a first message: its session start means idle.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub idle_at_start: bool,
    /// Headless only: JSON lines written to stdin right after spawn.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stdin_lines: Option<Vec<Value>>,
    pub setup_files: Vec<SetupFile>,
    pub preconditions: Vec<Precondition>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MessageSource {
    /// The person's own words.
    User,
    /// Captain, another agent or the daemon: must never pass as the person.
    Relay,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Now,
    Next,
    Later,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxMessage {
    pub role: String,
    pub content: String,
}

/// Claude's cross-session inbox frame, one JSON line on the inbox socket.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InboxFrame {
    #[serde(rename = "type")]
    pub kind: String,
    pub session_id: String,
    pub message: InboxMessage,
    pub msg_id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub priority: Option<Priority>,
}

/// How to deliver text, an interrupt or an exit request.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "via", rename_all = "snake_case")]
pub enum SendAction {
    Socket {
        path: String,
        frame: InboxFrame,
    },
    /// One JSON line on a headless run's stdin.
    Stdin {
        line: Value,
    },
    /// Typed into the terminal; only at an empty input prompt.
    #[serde(rename_all = "camelCase")]
    Pty {
        bytes: String,
        require_input_prompt: bool,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Cursor {
    pub row: usize,
    pub col: usize,
}

/// Read-only view of a run's screen.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenProbe {
    pub lines: Vec<String>,
    pub cursor: Cursor,
    pub cols: u16,
    pub rows: u16,
}

/// A raw native signal: a hook payload, one stream-json line, or a look at the screen or
/// the log.
#[derive(Debug, Clone, PartialEq)]
pub enum RawSignal {
    /// Hook event name (`Stop`, `PostToolUse`…) or `statusline`.
    Hook {
        name: String,
        data: Value,
    },
    Stream {
        data: Value,
    },
    Screen(ScreenProbe),
    /// The end of the session's log, while the agent works ([`Adapter::failures_in_log`]).
    Log(String),
}

/// What the adapter knows about the run it translates for.
#[derive(Debug, Clone, Copy)]
pub struct RunContext<'a> {
    pub run_id: &'a str,
    pub state: RunState,
    pub plan: &'a LaunchPlan,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalDecision {
    pub allow: bool,
    /// Told to the agent with a denial.
    pub message: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SignalSource {
    Hooks,
    Stream,
    Heuristic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Approvals {
    /// An ask is only a reminder to answer in the terminal.
    Notify,
    /// The hook stays open until the person decides; its output carries the decision.
    Decide,
}

/// The commands an agent's own auto mode looks at.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Judged {
    Every,
    /// What stays inside its sandbox runs unseen.
    LeavingSandbox,
    /// It has no such mode: what leaves the sandbox is the person's to decide.
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Capabilities {
    pub resume: bool,
    pub signals: SignalSource,
    pub tool_allow_list: bool,
    pub approvals: Approvals,
    pub headless: bool,
    #[serde(skip)]
    pub auto_judges: Judged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ref {
    pub kind: RefKind,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RefKind {
    Pr,
    Url,
    File,
    Commit,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SessionSource {
    Startup,
    Resume,
    Fork,
    Clear,
    Compact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BlockedKind {
    WorkspaceTrust,
    Network,
    /// Another question Claude asks before it starts a session; the detail is what it asks.
    StartDialog,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    RateLimit,
    Api,
    Auth,
    /// Claude does not know the model, or the account may not use it.
    Model,
    /// The run hit its `--max-budget-usd` cap and stopped working (§21.4).
    Budget,
    Other,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UsageSource {
    Statusline,
    Stream,
}

/// Agent-neutral events (§8.1). Everything else in the daemon consumes only these and never reads
/// raw agent fields.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "t", rename_all = "snake_case")]
pub enum AgentEvent {
    #[serde(rename_all = "camelCase")]
    SessionStarted {
        session_ref: String,
        source: SessionSource,
    },
    /// Input that starts or joins a turn.
    #[serde(rename_all = "camelCase")]
    UserInput {
        text: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        msg_id: Option<String>,
        mid_turn: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        origin: Option<Origin>,
    },
    TurnStarted,
    AssistantText {
        text: String,
    },
    ToolCall {
        name: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        answers: Option<Vec<String>>,
        summary: String,
        #[serde(skip_serializing_if = "Option::is_none")]
        ok: Option<bool>,
        #[serde(skip_serializing_if = "Option::is_none")]
        refs: Option<Vec<Ref>>,
        /// The PR this call opened, as opposed to those its output mentions (`refs`). For the
        /// daemon only: not part of the event's recorded shape.
        #[serde(skip)]
        opened_pr: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    TurnEnded {
        #[serde(skip_serializing_if = "Option::is_none")]
        last_message: Option<String>,
        background_work: bool,
    },
    #[serde(rename_all = "camelCase")]
    NeedsApproval {
        request_id: String,
        tool: String,
        detail: String,
    },
    Blocked {
        kind: BlockedKind,
        #[serde(skip_serializing_if = "Option::is_none")]
        detail: Option<String>,
    },
    Error {
        kind: ErrorKind,
        message: String,
        retryable: bool,
    },
    /// The account has used up a limit, which resets at this time (ms since 1970).
    #[serde(rename_all = "camelCase")]
    LimitUsedUp {
        resets_at: i64,
    },
    Interrupted,
    SessionEnded {
        #[serde(skip_serializing_if = "Option::is_none")]
        reason: Option<String>,
    },
    /// Cost and context, cumulative for the session.
    #[serde(rename_all = "camelCase")]
    Usage {
        source: UsageSource,
        estimate: bool,
        #[serde(skip_serializing_if = "Option::is_none", serialize_with = "js_number")]
        cost_usd: Option<f64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tokens_in: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        tokens_out: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ctx_tokens: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none")]
        ctx_window: Option<u64>,
        #[serde(skip_serializing_if = "Option::is_none", serialize_with = "js_number")]
        ctx_pct: Option<f64>,
    },
}

/// The error type of adapters: a plan that cannot be made.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanError(pub String);

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for PlanError {}

/// Where a message the person sent is, as the agent's own log has it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InputState {
    /// Not in the log (yet).
    Unknown,
    /// In the agent's own queue: it has not read it.
    Queued,
    /// The agent is on it. `first`: nothing in this session was answered before it.
    Working { first: bool },
    /// Its turn is over.
    Done,
}

/// Keys that take back a message in the agent's terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RecallKeys {
    /// Queued messages back into the input box, all of the person's at once.
    pub pull_queue: &'static str,
    /// Stop the turn; with no output yet, its message goes back into the box unread.
    pub stop_turn: &'static str,
    pub clear_box: &'static str,
}

/// One agent kind. Implementations hold per-run translation state, so they are shared, not copied.
pub trait Adapter: Send + Sync {
    fn id(&self) -> &'static str;
    fn capabilities(&self) -> Capabilities;
    /// Whether the log says of a turn that it failed; the daemon then reads its end while the agent
    /// works.
    fn failures_in_log(&self) -> bool {
        false
    }
    /// Whether a command may end, and say so, after the turn that started it: no sign of work then.
    fn tools_outlive_turns(&self) -> bool {
        false
    }
    fn plan(&self, spec: &SpawnSpec) -> Result<LaunchPlan, PlanError>;
    /// Ways to deliver a message, tried in order. `msg_id` lets the daemon match the resulting
    /// `user_input` to the delivery.
    fn send(
        &self,
        ctx: &RunContext<'_>,
        text: &str,
        msg_id: &str,
        from: MessageSource,
    ) -> Result<Vec<SendAction>, PlanError>;
    fn interrupt(&self, ctx: &RunContext<'_>) -> Option<SendAction>;
    /// Ways to end the session, tried in order before signals.
    fn exit(&self, ctx: &RunContext<'_>) -> Vec<SendAction>;
    /// Native signals → neutral events. Never fails on unknown input.
    fn translate(&self, raw: &RawSignal, ctx: &RunContext<'_>) -> Vec<AgentEvent>;
    /// What `raw` shows of the kind of work the agent does; `None` when it is about something else.
    fn tool_step(&self, _raw: &RawSignal) -> Option<ToolStep> {
        None
    }
    /// The tool calls that start or end in a line of a headless run's stream.
    fn tool_talk(&self, _raw: &RawSignal) -> Vec<ToolTalk> {
        Vec::new()
    }
    /// A command that checks the code, as it starts or ends; `None` for anything else.
    fn check_call(&self, _raw: &RawSignal) -> Option<CheckCall> {
        None
    }
    /// pty delivery only happens at an empty input prompt (§6.2).
    fn is_at_input_prompt(&self, screen: &ScreenProbe) -> bool;
    /// Keys that close a pop-up the agent opened on its own (no question for anyone, e.g. a
    /// plugin suggestion), when `screen` shows one. Sent only while the pop-up is still drawn.
    fn dismiss_popup(&self, _screen: &ScreenProbe) -> Option<&'static str> {
        None
    }
    /// Keys that put text left unsent in the input box aside, when `screen` shows some and doing so
    /// loses nothing.
    fn draft_aside_keys(&self, _screen: &ScreenProbe) -> Option<&'static str> {
        None
    }
    /// Keys that bring text set aside back into the box, when it is empty.
    fn draft_back_keys(&self, _screen: &ScreenProbe) -> Option<&'static str> {
        None
    }
    /// How a message is taken back in this agent's terminal; `None`: it cannot be.
    fn recall_keys(&self) -> Option<RecallKeys> {
        None
    }
    /// Where the newest message with this text is, from the session log (or its tail).
    fn input_state(&self, _log: &str, _text: &str) -> InputState {
        InputState::Unknown
    }
    /// As [`Self::input_state`], for a message from anyone, given to the agent at `since` (ISO).
    fn message_states(&self, _log: &str, messages: &[(&str, &str)]) -> Vec<InputState> {
        vec![InputState::Unknown; messages.len()]
    }
    /// Messages pulled back out of the queue in this stretch of the session log.
    fn pulled_back(&self, _log: &str) -> Vec<String> {
        Vec::new()
    }
    /// The input box holds text (not a hint).
    fn box_has_text(&self, _screen: &ScreenProbe) -> bool {
        false
    }
    /// Whether hook `signal` asks permission for a lookup so plainly harmless that the daemon
    /// allows it without asking the person.
    /// Never one that names Captain's own secrets under `captain_home`.
    fn asks_only_to_read(&self, _signal: &str, _payload: &Value, _captain_home: &Path) -> bool {
        false
    }
    /// The processes a command ends that `signal` asks permission for and that does nothing else;
    /// empty for any other. Whose they are is the caller's to check.
    fn only_ends(&self, _signal: &str, _payload: &Value) -> Vec<i32> {
        Vec::new()
    }
    /// What the call that `signal` announces would write on a PR or an issue on GitHub.
    fn posting(&self, _signal: &str, _payload: &Value) -> Option<Posting> {
        None
    }
    /// The reply that keeps the call whose hook is waiting from running and says why.
    fn refusal_reply(&self, _why: &str) -> Option<String> {
        None
    }
    /// Whether `signal` asks to run only what belongs to the repository at
    /// `folder` (its make targets, scripts, tests and builds) or to read what holds no secrets.
    fn runs_own_code(
        &self,
        _signal: &str,
        _payload: &Value,
        _folder: &Path,
        _captain_home: &Path,
    ) -> bool {
        false
    }
    /// What makes two requests to run a command the same call: the directory and the command
    /// without the lookups and log files around it, or the repository when all they do is commit
    /// there. `None` when `signal` is no such request.
    fn exact_call(&self, _signal: &str, _payload: &Value) -> Option<String> {
        None
    }
    /// How to ask the model one question without a session; `None`: this agent cannot.
    fn question_plan(&self, _q: &Question) -> Option<QuestionPlan> {
        None
    }
    /// The answer in what the plan's program printed, or why there is none.
    fn answer(&self, _stdout: &str) -> Result<Answer, NoAnswer> {
        Err(NoAnswer {
            why: "this agent answers no single question".into(),
            passes: false,
        })
    }
    /// What the waiting approval hook prints to hand the agent a decision.
    fn approval_reply(&self, decision: &ApprovalDecision) -> Option<String>;
    /// What the prompt hook prints about a prompt that neither the person nor Captain wrote, so the
    /// agent does not take it for the person's; `None`: the agent knows by itself.
    fn stray_prompt_reply(&self, _prompt: &str) -> Option<String> {
        None
    }
    /// What the prompt hook prints to have the agent read `note` beside the prompt; `None`: this
    /// agent cannot be told anything there.
    fn prompt_note_reply(&self, _note: &str) -> Option<String> {
        None
    }
    /// Drop per-run translation state once the run is over.
    fn forget(&self, run_id: &str);
    /// Where the agent keeps the log of session `session_ref`, most likely first; the daemon reads
    /// them (adapters do no IO). `env` is the run's launch environment.
    fn session_log_paths(
        &self,
        _env: &BTreeMap<String, String>,
        _cwd: &str,
        _session_ref: &str,
    ) -> Vec<std::path::PathBuf> {
        Vec::new()
    }
    /// Folders that hold the session's log under a name that ends in `<session_ref>.jsonl`, for an
    /// agent whose log has more in its name than can be known.
    fn session_log_dirs(
        &self,
        _env: &BTreeMap<String, String>,
        _session_ref: &str,
    ) -> Vec<std::path::PathBuf> {
        Vec::new()
    }
    /// Whether the agent refused its own calls after `since` because nothing could check them.
    fn session_unchecked(&self, _log: &str, _since: &str) -> bool {
        false
    }
    /// The steps of one session log. Never fails: a line it can't read is skipped.
    fn session_steps(&self, _log: &str) -> Vec<SessionStep> {
        Vec::new()
    }
    /// The parts of the session's opening prompt, when its log records them.
    fn session_context(&self, _log: &str) -> Option<SessionContext> {
        None
    }
    /// What the agent said at the end of its last finished turn.
    fn session_closing(&self, _log: &str) -> Option<ClosingReply> {
        None
    }
    /// Every shell command of the session, whole, without what looks like a secret.
    fn session_commands(&self, _log: &str) -> Vec<SessionCommand> {
        Vec::new()
    }
}

/// Numbers as JavaScript writes them: a whole number has no fraction (`6`, not `6.0`).
#[allow(clippy::ref_option, clippy::cast_possible_truncation)]
fn js_number<S: serde::Serializer>(n: &Option<f64>, s: S) -> Result<S::Ok, S::Error> {
    match n {
        Some(v) if v.fract() == 0.0 && v.abs() < 9e15 => s.serialize_i64(*v as i64),
        Some(v) => s.serialize_f64(*v),
        None => s.serialize_none(),
    }
}
