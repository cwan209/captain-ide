//! The entities core reads and writes, shaped as the protocol's JSON (camelCase), so a value
//! serializes exactly as the TS daemon sent it. Field order follows the protocol's schemas.

use serde::{Deserialize, Serialize};

use crate::domains::plans::{PlanMockup, PlanParts};
use crate::json;

macro_rules! string_enum {
    ($(#[$m:meta])* $name:ident { $($variant:ident = $text:literal),+ $(,)? }) => {
        $(#[$m])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
        pub enum $name {
            $(#[serde(rename = $text)] $variant),+
        }

        impl $name {
            pub const ALL: &'static [Self] = &[$(Self::$variant),+];

            #[must_use]
            pub const fn as_str(self) -> &'static str {
                match self { $(Self::$variant => $text),+ }
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str(self.as_str())
            }
        }
    };
}

string_enum!(TaskPhase { Draft = "draft", Approved = "approved" });
string_enum!(
    /// Only what a person or agent wrote. Display state is derived (§5.2), never stored.
    TaskIntent { Todo = "todo", Blocked = "blocked", Verify = "verify", Done = "done", Cancelled = "cancelled" }
);
string_enum!(
    /// Derived by core for display. Nobody writes it.
    DisplayState {
        Draft = "draft", Todo = "todo", Ready = "ready", Running = "running", Failed = "failed",
        Blocked = "blocked", Verify = "verify", Done = "done", Cancelled = "cancelled",
        Archived = "archived",
    }
);
string_enum!(Size { S = "S", M = "M", L = "L" });
string_enum!(TaskVerify { Key = "key", Own = "own", All = "all" });
string_enum!(
    /// Role of an agent run.
    RunRole { Captain = "captain", Leader = "leader", Worker = "worker", Verifier = "verifier" }
);
string_enum!(
    /// What a run is for when its role does not say (a plan check runs as a verifier, #194).
    RunPurpose { PlanCheck = "plan_check" }
);
string_enum!(
    /// §6.1. Transitions are [`RunState::can_transition`].
    RunState {
        Queued = "queued", Starting = "starting", Working = "working", Idle = "idle",
        WaitingPermission = "waiting_permission", Errored = "errored", Stuck = "stuck",
        Exited = "exited", Killed = "killed", Interrupted = "interrupted",
    }
);
string_enum!(Confidence { Certain = "certain", Guessed = "guessed" });
string_enum!(
    /// OSC 7501 program status as the agent reports it (`clear` is not kept).
    AgentStatus { Idle = "idle", Working = "working", Blocked = "blocked", Done = "done", Error = "error" }
);
string_enum!(
    /// What an agent works on right now, as its tools show it (1.59).
    RunActivity { Coding = "coding", Testing = "testing", Debugging = "debugging", Reading = "reading" }
);
string_enum!(AgentStatusKind { Permission = "permission", Question = "question", Auth = "auth" });
string_enum!(AskKind {
    Question = "question", VerifyFail = "verify_fail", Stuck = "stuck", PlanReview = "plan_review",
    Permission = "permission", Interrupted = "interrupted", Event = "event",
});
string_enum!(AskState { Open = "open", Answered = "answered", Dismissed = "dismissed" });
string_enum!(VerdictResult { Pass = "pass", Partial = "partial", Fail = "fail" });
string_enum!(VerdictStage { Commands = "commands", Verifier = "verifier" });
string_enum!(
    /// A model trial's life (§21.2).
    TrialState { Running = "running", Done = "done", Stopped = "stopped", Picked = "picked" }
);
string_enum!(
    /// How one trial variant ended (§21.3); `Asked` waits on an ask.
    TrialOutcome {
        Running = "running", Finished = "finished", Failed = "failed", OverBudget = "over_budget",
        Stopped = "stopped", Asked = "asked",
    }
);
string_enum!(TrialCommands { Pass = "pass", Fail = "fail", None = "none" });
string_enum!(
    /// Where a message to an agent came from (`captain_messages.origin`, §11).
    Origin { User = "user", Agent = "agent", System = "system", CaptainSay = "captain_say" }
);
string_enum!(CaptainMessageKind {
    UserText = "user_text", AssistantText = "assistant_text", ToolCall = "tool_call", Event = "event",
});
string_enum!(CommentField {
    Title = "title", Brief = "brief", Acceptance = "acceptance", PlanProse = "plan_prose", Node = "node",
    Code = "code", Mockup = "mockup",
});
string_enum!(
    /// Which version of a file a diff line number counts in.
    CodeSide { Old = "old", New = "new" }
);
string_enum!(CommentThreadState { Open = "open", Resolved = "resolved", Orphaned = "orphaned" });
string_enum!(SourceKindName { GithubPr = "github-pr" });
string_enum!(SourceState { Ok = "ok", Error = "error", Backoff = "backoff" });

impl RunState {
    /// The run state machine (§6.1), as protocol `RUN_TRANSITIONS`.
    #[must_use]
    pub const fn next(self) -> &'static [Self] {
        use RunState::{
            Errored, Exited, Idle, Interrupted, Killed, Queued, Starting, Stuck, WaitingPermission,
            Working,
        };
        match self {
            Queued => &[Starting, Killed],
            Starting => &[Working, Idle, Errored, Stuck, Exited, Killed, Interrupted],
            Working => &[
                Idle,
                WaitingPermission,
                Errored,
                Stuck,
                Exited,
                Killed,
                Interrupted,
            ],
            Idle => &[Working, Exited, Killed, Interrupted],
            WaitingPermission => &[Working, Idle, Errored, Exited, Killed, Interrupted],
            Errored => &[Working, Idle, Exited, Killed, Interrupted],
            // A late hook signal brings a stuck run back.
            Stuck => &[
                Working,
                Idle,
                WaitingPermission,
                Errored,
                Exited,
                Killed,
                Interrupted,
            ],
            // Terminal. Resuming a session creates a new run with resumedFrom set.
            Exited | Killed | Interrupted => &[],
        }
    }

    #[must_use]
    pub fn can_transition(self, to: Self) -> bool {
        self.next().contains(&to)
    }

    #[must_use]
    pub const fn is_terminal(self) -> bool {
        self.next().is_empty()
    }

    /// The run holds a process (counts against concurrency limits).
    #[must_use]
    pub const fn is_live(self) -> bool {
        !matches!(self, Self::Queued) && !self.is_terminal()
    }
}

/// What happened to a task's size (protocol 1.91.0).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReshapedHow {
    /// Part of its work became a task of its own.
    SplitInto,
    /// It is such a part.
    SplitFrom,
    /// It took over the work of another.
    Merged,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Reshaped {
    pub how: ReshapedHow,
    /// The other task, and its title then.
    pub task_id: String,
    pub title: String,
    pub why: String,
    /// A worker was on this one already.
    pub under_way: bool,
}

/// A task definition (§5.2). Runs are separate: one task, many runs.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Task {
    pub id: String,
    pub parent_id: Option<String>,
    #[serde(with = "json::num")]
    pub ord: f64,
    pub title: String,
    pub brief: String,
    pub acceptance: String,
    pub phase: TaskPhase,
    pub intent: TaskIntent,
    pub archived_at: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub size: Option<Size>,
    pub leader_run_id: Option<String>,
    pub picked_run_id: Option<String>,
    /// The repository a top-level task's tree works in (§15.1); null on subtasks and for the
    /// workspace itself. Events before 1.4.0 have none.
    #[serde(default)]
    pub repo: Option<String>,
    /// A plan option (#108). Events before 1.10.0 have none.
    #[serde(default)]
    pub is_option: bool,
    /// The tree works in no repository (§15.2). Events before 1.13.0 have none.
    #[serde(default)]
    pub no_repo: bool,
    /// Each direct subtask gets its own PR and this top-level task none (1.41.0). `None`: nobody
    /// chose, which means one PR for the tree.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pr_per_subtask: Option<bool>,
    /// What a verifier checks here (1.78.0). `None`: nobody chose.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub verify: Option<TaskVerify>,
    /// Splits and merges after the plan was approved, oldest first (1.91.0).
    #[serde(
        default,
        skip_serializing_if = "Vec::is_empty",
        deserialize_with = "json::list_or_text"
    )]
    pub reshaped: Vec<Reshaped>,
    /// CAS version: every write increments it.
    pub version: i64,
    pub created_at: String,
    pub updated_at: String,
}

/// "blocker blocks blocked".
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskDep {
    pub blocker_id: String,
    pub blocked_id: String,
    /// The PR of the first has to be merged: true while it is not, false once it is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_merged: Option<bool>,
    /// What the second needs of the first is on the branch it starts from: it does not wait for the
    /// rest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handed_on: Option<bool>,
}

/// Aggregates over a subtree, for home-page badges.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskBadges {
    pub total: i64,
    pub done: i64,
    pub running: i64,
    pub failed: i64,
    pub asks_for_user: i64,
    /// Every run on the task and below it, archived children included.
    #[serde(with = "json::num")]
    pub cost_usd: f64,
    pub cost_is_estimate: bool,
    /// This task's own runs only.
    #[serde(with = "json::num")]
    pub own_cost_usd: f64,
}

/// The newest verdict on a task, as tree views show it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VerdictBrief {
    pub stage: VerdictStage,
    pub result: VerdictResult,
    pub passed: Option<i64>,
    pub total: Option<i64>,
    pub created_at: String,
}

/// A task plus everything core derives about it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskNode {
    #[serde(flatten)]
    pub task: Task,
    pub display_state: DisplayState,
    pub ready: bool,
    pub wave: Option<i64>,
    pub on_critical_path: bool,
    pub current_run_id: Option<String>,
    pub child_count: i64,
    pub badges: TaskBadges,
    pub verdict: Option<VerdictBrief>,
}

/// A run as clients see it (§5.3). Process details and the run token stay in [`RunRecord`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: String,
    pub task_id: Option<String>,
    pub role: RunRole,
    #[serde(default)]
    pub purpose: Option<RunPurpose>,
    pub adapter: String,
    pub model: String,
    pub effort: Option<String>,
    pub cwd: String,
    pub session_ref: Option<String>,
    pub resumed_from: Option<String>,
    pub state: RunState,
    pub confidence: Confidence,
    pub taken_over: bool,
    pub last_signal: Option<String>,
    pub last_signal_at: Option<String>,
    pub tokens_in: i64,
    pub tokens_out: i64,
    #[serde(with = "json::opt_num")]
    pub cost_usd: Option<f64>,
    pub cost_is_estimate: bool,
    pub ctx_tokens: Option<i64>,
    pub ctx_window: Option<i64>,
    #[serde(with = "json::opt_num")]
    pub ctx_pct: Option<f64>,
    pub diff_stat: Option<String>,
    pub exit_code: Option<i64>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub ended_at: Option<String>,
    /// The trial this run is a variant of (§21). Left off the wire when absent, as before 1.19.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub trial_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub variant: Option<i64>,
    /// What the agent itself last said over OSC 7501; absent until it says something (1.27).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_status: Option<AgentStatus>,
    /// Only means something while `agent_status` is blocked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub agent_status_kind: Option<AgentStatusKind>,
    /// What it works on right now (1.59). The daemon fills it in for clients; it is in no column.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub activity: Option<RunActivity>,
}

/// A run as the daemon sees it: the wire [`Run`] plus process details and the run token, which
/// never leave the daemon.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RunRecord {
    #[serde(flatten)]
    pub run: Run,
    pub pid: Option<i64>,
    pub pgid: Option<i64>,
    pub sid: Option<i64>,
    pub pid_start: Option<String>,
    pub daemon_epoch: Option<i64>,
    /// Secret. Never put it in an event payload or a wire response.
    pub run_token: String,
    pub log_path: String,
    pub last_output_at: Option<String>,
    /// The session's spend before this run, taken off the running total the agent reports, so
    /// `cost_usd` is what this run spent (#182). Null until the run reports a cost.
    #[serde(with = "json::opt_num")]
    pub cost_base_usd: Option<f64>,
}

/// Summed run costs (§8.3), in USD.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CostSum {
    #[serde(with = "json::num")]
    pub usd: f64,
    pub is_estimate: bool,
    pub sessions: i64,
}

/// Something that needs an answer (§5.4).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Ask {
    pub id: String,
    pub task_id: Option<String>,
    pub run_id: Option<String>,
    pub kind: AskKind,
    /// `user`, `captain` or `leader:<run id>`.
    pub route_to: String,
    pub author: String,
    pub body: String,
    pub answer: Option<String>,
    pub decision_wiki_id: Option<String>,
    pub state: AskState,
    pub created_at: String,
    pub answered_at: Option<String>,
    /// Since 1.6.0 (null on older asks).
    #[serde(default)]
    pub closed_by: Option<String>,
    #[serde(default)]
    pub close_reason: Option<String>,
    /// Answers the asker suggests (1.29.0); left off the wire when there are none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<String>,
    /// The option the asker goes on with instead of waiting (1.71.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub goes_on_with: Option<String>,
    /// Why the daemon raised it, an [`AskReason`](captain_protocol::AskReason) code (1.50.0). Kept
    /// as text: a newer daemon may have written one this build does not know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

impl Ask {
    /// Whether the daemon raised it for `reason`.
    #[must_use]
    pub fn is_for(&self, reason: captain_protocol::AskReason) -> bool {
        self.reason.as_deref() == Some(reason.as_str())
    }

    /// [`Ask::is_for`], and also true of a card from before cards had a reason that starts with
    /// `old_lead`: those stay open across an upgrade.
    #[must_use]
    pub fn is_card(&self, reason: captain_protocol::AskReason, old_lead: &str) -> bool {
        self.is_for(reason)
            || (self.reason.is_none()
                && self.author == "system"
                && self.text().starts_with(old_lead))
    }

    /// The body as a daemon of today writes it: cards from before the product was renamed stay open
    /// across the upgrade, and a second one must not join them. For comparing, not for showing.
    #[must_use]
    pub fn text(&self) -> std::borrow::Cow<'_, str> {
        captain_protocol::renamed(&self.body)
    }
}

/// One tree's open asks (`ask.trees`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AskTree {
    pub root_id: String,
    pub title: String,
    pub asks: Vec<Ask>,
}

/// One row of the Captain dock (§11, `captain_messages`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CaptainMessage {
    pub id: String,
    pub run_id: String,
    pub turn_id: String,
    pub origin: Origin,
    pub kind: CaptainMessageKind,
    pub body: String,
    pub ok: Option<bool>,
    pub created_at: String,
}

/// A Captain checkpoint (§11).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Checkpoint {
    pub id: String,
    pub created_at: String,
    pub run_id: Option<String>,
    pub note: String,
    pub digest: String,
    pub rotate: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Comment {
    pub id: String,
    pub thread_id: String,
    pub author: String,
    pub body: String,
    pub created_at: String,
}

/// Where a quote is in its field's current text, in UTF-16 code units (JS string indexes).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommentAnchor {
    pub start: usize,
    pub end: usize,
}

/// The diff lines a `code` thread was written on, numbered as in the diff the person read.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CodeSpot {
    pub path: String,
    pub side: CodeSide,
    pub line: u32,
    /// Last line, inclusive.
    pub end_line: u32,
}

/// Where on a plan's mockup a `mockup` thread was written.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MockupSpot {
    /// `#home`.
    pub page: String,
    /// The mockup the person saw.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hash: Option<String>,
    /// A CSS path to the element.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<String>,
    /// The point in it, in thousandths of its width and height.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub x: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub y: Option<u32>,
    /// How wide the page was laid out, in CSS pixels.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
}

/// `the mockup, page #home at `h1`, 390 px wide`, for an agent that has the file.
impl std::fmt::Display for MockupSpot {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the mockup, page {}", self.page)?;
        if let Some(at) = &self.at {
            write!(f, " at `{at}`")?;
        }
        match self.width {
            Some(width) => write!(f, ", seen {width} px wide"),
            None => Ok(()),
        }
    }
}

/// A thread anchored to quoted text (§5.5).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CommentThread {
    pub id: String,
    pub task_id: String,
    pub root_id: String,
    pub field: CommentField,
    /// Only on a `code` thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub code: Option<CodeSpot>,
    /// Only on a `mockup` thread.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub spot: Option<MockupSpot>,
    pub quote: String,
    pub prefix: String,
    pub suffix: String,
    pub state: CommentThreadState,
    pub label: Option<String>,
    pub anchor: Option<CommentAnchor>,
    pub comments: Vec<Comment>,
    pub created_at: String,
    pub updated_at: String,
}

impl CommentThread {
    /// What a `mockup` thread is on, in words: the element's own text, when it has one, is what
    /// finds it again in a file the leader has changed since.
    #[must_use]
    pub fn on_mockup(&self) -> String {
        let place = (self.spot.as_ref()).map_or_else(|| "the mockup".into(), ToString::to_string);
        if self.quote.is_empty() {
            place
        } else {
            format!("{place}: \"{}\"", self.quote)
        }
    }

    /// A plan check's finding the person never wrote on. Approving the plan with it open decides
    /// it: the plan runs as it is. (A `reshape:` label is a suggestion on a running tree.)
    #[must_use]
    pub fn passed_over(&self) -> bool {
        self.label
            .as_deref()
            .is_some_and(|l| !l.starts_with("reshape:"))
            && self
                .comments
                .first()
                .is_some_and(|c| c.author.starts_with("run:"))
            && self.comments.iter().all(|c| c.author != "user")
    }
}

/// The prose half of a task's plan (§5.2).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    pub root_task_id: String,
    pub prose: String,
    /// What `prose` was made from, when the plan was written in parts (protocol 1.44).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parts: Option<PlanParts>,
    /// What its pages will look like (protocol 1.73).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mockup: Option<PlanMockup>,
    pub version: i64,
    pub approved_at: Option<String>,
    pub approved_by: Option<String>,
}

/// Where a task field starts in generated PLAN.md.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PlanSection {
    pub task_id: String,
    pub field: CommentField,
    pub line: usize,
    pub col: usize,
}

/// A polled external source (§14).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Source {
    pub id: String,
    pub name: String,
    pub kind: SourceKindName,
    pub config: serde_json::Map<String, serde_json::Value>,
    pub watch: Option<Vec<String>>,
    pub interval_sec: i64,
    pub enabled: bool,
    pub state: SourceState,
    pub last_error: Option<String>,
    pub last_polled_at: Option<String>,
    pub created_at: String,
}

/// A subscription (§14.4). `match` and `actions` were checked against the protocol schema by the
/// caller; core keeps them as JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Watch {
    pub id: String,
    pub task_id: Option<String>,
    pub source_id: Option<String>,
    #[serde(rename = "match")]
    pub matcher: serde_json::Map<String, serde_json::Value>,
    pub actions: Vec<serde_json::Value>,
    pub created_by: String,
    /// `task_closed`, `forever` or an ISO time.
    pub until: String,
    pub paused: bool,
    pub created_at: String,
}

/// One verification of a task's work (§5.3).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub id: String,
    pub task_id: String,
    pub run_id: Option<String>,
    pub verifier_run_id: Option<String>,
    pub stage: VerdictStage,
    pub result: VerdictResult,
    pub passed: Option<i64>,
    pub total: Option<i64>,
    pub summary: String,
    pub created_at: String,
}
