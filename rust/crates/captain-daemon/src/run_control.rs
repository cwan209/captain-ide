//! What the business domains (scheduler, verify, plan check, integration, asks) need from the
//! runs domain, as a trait the runs domain implements (L3). The domains never hold the supervisor.
//!
//! Bus messages the runs domain emits for them are defined here too: [`RunChanged`] whenever a
//! run's row changes, [`AgentEventMsg`] for every neutral agent event.

use captain_adapters::{AgentEvent, Origin, RunPolicy};
use captain_core::{Run, RunPurpose, RunRole};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use crate::domain::BoxFuture;

/// Continue an earlier run's session in a new run (§7.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resume {
    pub from: String,
    pub note: Option<String>,
}

/// What a new run is started with.
#[derive(Debug, Clone, PartialEq)]
pub struct StartRunRequest {
    pub task_id: Option<String>,
    pub role: RunRole,
    /// What the run is for, when its role does not say (a plan check runs as a verifier).
    pub purpose: Option<RunPurpose>,
    pub brief: String,
    pub model: String,
    pub effort: Option<String>,
    /// Default: the task's place; required for runs without a task (Captain).
    pub cwd: Option<String>,
    pub policy: Option<RunPolicy>,
    pub adapter: Option<String>,
    pub resume: Option<Resume>,
    /// A pty even for a headless role.
    pub interactive: bool,
    /// Headless even for a role that gets a pty (a trial variant's worker, §21.2).
    pub headless: bool,
    /// Set when the run is one variant of a model trial (§21).
    pub trial: Option<captain_core::domains::runs::RunTrial>,
    /// Only answers about its finished task: read-only, whatever its role.
    pub follow_up: bool,
    /// Words in its first prompt that the next daemon gives it, if this one dies first.
    pub words: Option<(String, Origin)>,
}

impl StartRunRequest {
    #[must_use]
    pub fn new(task_id: &str, role: RunRole, brief: String, model: String) -> Self {
        Self {
            task_id: Some(task_id.to_owned()),
            role,
            purpose: None,
            brief,
            model,
            effort: None,
            cwd: None,
            policy: None,
            adapter: None,
            resume: None,
            interactive: false,
            headless: false,
            trial: None,
            follow_up: false,
            words: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct StopOptions {
    pub force: bool,
    /// The run's work is finished (not interrupted): its stop is not a failure.
    pub finished: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SendOutcome {
    Delivered,
    Queued,
    AskedUser,
}

/// Set in the data of the error a start ends with when the run was stopped, or its task archived,
/// before its process was up.
pub const STOPPED_EARLY: &str = "stoppedBeforeStart";

/// Someone stopped the run on purpose: nothing went wrong, and there is nothing to tell.
#[must_use]
pub fn stopped_early(err: &CaptainError) -> bool {
    let data = err.body.data.as_ref();
    data.is_some_and(|d| d.get(STOPPED_EARLY).is_some())
}

/// What the daemon says to work that asks for something while it stops.
pub const STOPPING: &str = "the daemon is stopping";

#[must_use]
pub fn stopping() -> CaptainError {
    CaptainError::new(ErrorCode::DaemonUnavailable, STOPPING)
}

/// The work was cut off by the daemon's own stop. The next daemon takes it up again, so there is
/// nothing to tell: "could not start" cards came from every restart, and held the task back after
/// it (Mac mini 12/23).
#[must_use]
pub fn cut_off(err: &CaptainError) -> bool {
    err.code() == ErrorCode::DaemonUnavailable && err.body.message == STOPPING
}

pub trait RunControl: Send + Sync {
    fn start_run<'a>(
        &'a self,
        req: StartRunRequest,
        actor: &'a str,
    ) -> BoxFuture<'a, Result<Run, CaptainError>>;

    fn stop_run<'a>(
        &'a self,
        run_id: &'a str,
        opts: StopOptions,
    ) -> BoxFuture<'a, Result<Run, CaptainError>>;

    fn send_to_run<'a>(
        &'a self,
        run_id: &'a str,
        text: &'a str,
        origin: Origin,
    ) -> BoxFuture<'a, Result<SendOutcome, CaptainError>>;

    /// Words of the person (or Captain) to a task's agent, also after its run ended: the session is
    /// resumed. `text` is what the agent reads; `words` is what goes on the task as said, for its
    /// verifier. Default: a plain send.
    fn write_to_agent<'a>(
        &'a self,
        run_id: &'a str,
        text: &'a str,
        _words: &'a str,
        origin: Origin,
    ) -> BoxFuture<'a, Result<SendOutcome, CaptainError>> {
        self.send_to_run(run_id, text, origin)
    }

    /// Starts an agent on a task a person opened again: `prev`, its last one, goes on in its own
    /// conversation (`runs/service/reopened.rs`). Where that is impossible a new one starts with
    /// `req`. Default: a new one.
    fn take_up_again<'a>(
        &'a self,
        _prev: &'a str,
        req: StartRunRequest,
    ) -> BoxFuture<'a, Result<Run, CaptainError>> {
        self.start_run(req, "system")
    }

    /// When the task's agent was last given the brief as it then was, in [`Self::take_up_again`].
    /// Not under the store lock. Default: never.
    fn briefed_again_at(&self, _task_id: &str) -> Option<String> {
        None
    }

    /// Interrupt a headless run's turn, so it reports what it spent (a trial stop, §21.4). True
    /// when delivered. Default: nothing to interrupt.
    fn interrupt_run<'a>(&'a self, _run_id: &'a str) -> BoxFuture<'a, Result<bool, CaptainError>> {
        Box::pin(async { Ok(false) })
    }

    /// Goes on with the session of a trial variant's worker that the last daemon's end cut off
    /// (`runs/service/variants.rs`). Default: nothing to go on with.
    fn resume_variant<'a>(
        &'a self,
        _run_id: &'a str,
        _policy: RunPolicy,
    ) -> BoxFuture<'a, Result<Run, CaptainError>> {
        Box::pin(async { Err(unavailable()) })
    }

    /// A session that only answers about a finished task (`runs/service/follow_up.rs`): finishing
    /// the task again does not end it, reopening it does. Default: none.
    fn is_follow_up(&self, _run_id: &str) -> bool {
        false
    }

    /// Whether the run's last turn left background work running: idle, but not finished (§6.1).
    /// Default: none.
    fn has_background_work(&self, _run_id: &str) -> bool {
        false
    }

    /// Whether a start of an agent on the task is under way but has no run yet: checking out its
    /// worktree and installing the dependencies can take minutes. Default: none.
    fn is_preparing(&self, _task_id: &str) -> bool {
        false
    }

    /// Whether the run was stopped by an error that passes and will be told to go on. Default: no.
    fn goes_on_later(&self, _run_id: &str) -> bool {
        false
    }

    /// Whether the run was told to stop and has not ended yet. Not under the store lock. Default:
    /// never.
    fn is_stopping(&self, _run_id: &str) -> bool {
        false
    }

    /// Whether the person stopped this run themselves. Default: never.
    fn stopped_by_person(&self, _run_id: &str) -> bool {
        false
    }

    /// Keeps the person's `text` for a leader they stopped as it wrote the plan, until they let it
    /// go on. False: it is no such leader, so the text is still to be sent. Default: never.
    fn keep_for_go_on(&self, _run_id: &str, _text: &str) -> bool {
        false
    }

    /// Lifts the hold below if the person closed its card. Not under the store lock.
    fn release_starts(&self) {}

    /// Whether no agent may start for now, because agents end as soon as they start: on the task,
    /// or without one on any. Default: never.
    fn start_waits(&self, _task_id: Option<&str>) -> bool {
        false
    }

    /// Whether to try one start only, to see if agents work again. Default: no.
    fn starts_one(&self) -> bool {
        false
    }

    /// When a start that waits may be tried. Default: none waits.
    fn next_start(&self) -> Option<std::time::Instant> {
        None
    }

    /// The person answered the trust card of a run held at the trust check: start it again (#342).
    /// False when the run is not held there. Default: nothing held.
    fn start_again_after_trust<'a>(&'a self, _run_id: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(async { false })
    }

    /// The person or Quoll answered the card about an agent that a restart did not bring back: it
    /// goes on with these words. Default: no runs.
    fn go_on_with_answer<'a>(
        &'a self,
        _run_id: &'a str,
        _words: &'a str,
        _origin: Origin,
    ) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    /// The person named another model on the card of a run whose model Claude refused: set it on the
    /// task and start the run again. Default: no runs.
    fn model_chosen<'a>(
        &'a self,
        _run_id: &'a str,
        _model: &'a str,
        _actor: &'a str,
    ) -> BoxFuture<'a, Result<(), CaptainError>> {
        Box::pin(async { Ok(()) })
    }

    /// A permission ask whose hook still waits for the person's decision (TS
    /// `RunsService.isAwaitingApproval`).
    fn is_awaiting_approval(&self, ask_id: &str) -> bool;

    /// The person decided a card for a host the sandbox refused (#603): key the run's prompt.
    /// Default: no runs to key.
    fn network_decided<'a>(&'a self, _ask: &'a captain_core::Ask) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    /// The person agreed to words an agent wanted to post on GitHub; `again`: the last daemon may
    /// have posted them. Default: nothing is posted.
    fn post_agreed<'a>(&'a self, _ask: &'a captain_core::Ask, _again: bool) -> BoxFuture<'a, ()> {
        Box::pin(async {})
    }

    /// Whether a network prompt the sandbox drew sits under the run's ended turn (#636); its card
    /// is filed if so. Waits briefly for Claude to draw it. Default: none.
    fn sandbox_prompt<'a>(&'a self, _run_id: &'a str) -> BoxFuture<'a, bool> {
        Box::pin(async { false })
    }

    /// A daemon-written message carrying the person's words to Captain (TS
    /// `CaptainService.relay`): starts Captain if it is off.
    fn relay_to_captain<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<(), CaptainError>>;

    /// A system note to Captain (TS `CaptainService.notify('system', …)`).
    fn notify_captain<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<(), CaptainError>>;

    /// The same for news that needs no answer: it waits and goes along with the next message, since
    /// every turn reads the whole conversation again. Default: sent at once.
    fn mention_to_captain<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<(), CaptainError>> {
        self.notify_captain(text)
    }

    /// A hint for that Captain run that is not worth a turn: it goes under the person's next
    /// message. Default: dropped.
    fn style_note_captain(&self, _run_id: &str, _text: &str) {}
}

/// What ended an agent's turn and passes by itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoppedBy {
    /// Claude's servers were overloaded or could not be reached.
    Outage,
    /// The account's usage limit.
    Limit,
}

/// Captain's inbox as the runs domain forwards to it (the Captain domain implements it), so the
/// business domains keep talking to [`RunControl`] alone.
pub trait CaptainInbox: Send + Sync {
    /// The person's own words, as they type them in the chat; starts Captain when it is off.
    fn send<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<SendOutcome, CaptainError>>;
    /// The person's words wrapped by the daemon; starts Captain when it is off.
    fn relay<'a>(&'a self, text: &'a str) -> BoxFuture<'a, Result<(), CaptainError>>;
    /// Agent or daemon input; dropped when Captain is not running.
    fn notify<'a>(&'a self, origin: Origin, text: &'a str) -> BoxFuture<'a, ()>;
    /// News that needs no answer: goes along with Captain's next message.
    fn mention(&self, text: &str);
    /// What Captain is to know beside words the person just wrote to its run, if anything.
    fn beside<'a>(&'a self, run_id: &'a str, text: &'a str) -> BoxFuture<'a, Option<String>>;
    /// A hint that goes under the person's next message instead of being a turn of its own.
    fn style_note(&self, run_id: &str, text: &str);
    /// What stopped Captain's run is over: it gets back what it has not answered. False when there
    /// is nothing to tell it.
    fn go_on<'a>(&'a self, run_id: &'a str, by: StoppedBy) -> BoxFuture<'a, bool>;
    /// Captain sent a message to an agent of this task.
    fn passed_on(&self, task_id: &str);
}

/// Until the runs domain is plugged in nothing can start.
#[derive(Debug)]
pub struct NoRuns;

fn unavailable() -> CaptainError {
    CaptainError::new(
        ErrorCode::DaemonUnavailable,
        "the runs domain is not running",
    )
}

impl RunControl for NoRuns {
    fn start_run<'a>(
        &'a self,
        _: StartRunRequest,
        _: &'a str,
    ) -> BoxFuture<'a, Result<Run, CaptainError>> {
        Box::pin(async { Err(unavailable()) })
    }
    fn stop_run<'a>(
        &'a self,
        _: &'a str,
        _: StopOptions,
    ) -> BoxFuture<'a, Result<Run, CaptainError>> {
        Box::pin(async { Err(unavailable()) })
    }
    fn send_to_run<'a>(
        &'a self,
        _: &'a str,
        _: &'a str,
        _: Origin,
    ) -> BoxFuture<'a, Result<SendOutcome, CaptainError>> {
        Box::pin(async { Err(unavailable()) })
    }
    fn is_awaiting_approval(&self, _: &str) -> bool {
        false
    }
    fn relay_to_captain<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<(), CaptainError>> {
        Box::pin(async { Ok(()) })
    }
    fn notify_captain<'a>(&'a self, _: &'a str) -> BoxFuture<'a, Result<(), CaptainError>> {
        Box::pin(async { Ok(()) })
    }
}

/// A run's row changed (state, session, usage …). Emitted by the runs domain after the commit.
#[derive(Debug, Clone)]
pub struct RunChanged(pub Run);

/// A line the person submitted in a run's taken-over terminal (from their keys, never the daemon's).
#[derive(Debug, Clone)]
pub struct PersonTyped {
    pub run_id: String,
    pub text: String,
    /// Sent with `run.send` (the TUI message box) rather than typed in a taken-over terminal.
    pub sent: bool,
}

/// A tool call of a verifier (its run id) started or ended.
#[derive(Debug, Clone)]
pub struct ToolHeard(pub String, pub captain_adapters::ToolTalk);

/// A worker or verifier started or ended a command that checks the code of its task.
#[derive(Debug, Clone)]
pub struct CheckSeen {
    pub run: captain_core::Run,
    pub call: captain_adapters::CheckCall,
}

/// A neutral agent event of a run (TS `run.agent_event`).
#[derive(Debug, Clone)]
pub struct AgentEventMsg {
    pub run_id: String,
    pub ts: String,
    pub event: AgentEvent,
}

/// The display form of an id: kind prefix and the last 8 hex digits (`t_1a2b3c4d`).
#[must_use]
pub fn short_id(id: &str) -> String {
    match id.split_once('_') {
        Some((kind, hex)) => format!("{kind}_{}", &hex[hex.len().saturating_sub(8)..]),
        None => id.to_owned(),
    }
}

/// Git that changes refs, the index or files, as deny rules. A leader's sandbox already closes its
/// worktree and git directory; these are refused as well, so a gap in the sandbox (Mac mini 12/16:
/// Claude opened the git directory on its own) still leaves a read-only run unable to commit.
#[must_use]
pub fn git_writes() -> Vec<String> {
    // Not `git merge*`: `merge-tree` and `merge-base` only read. A leader that looked whether a
    // branch merges cleanly was refused, and asked the person instead (real Claude, 12/25).
    let merges = [
        "merge",
        "merge *",
        "merge-file*",
        "merge-index*",
        "mergetool*",
    ];
    let all = [
        "add",
        "am",
        "apply",
        "branch",
        "checkout",
        "cherry-pick",
        "clean",
        "commit",
        "mv",
        "pull",
        "push",
        "rebase",
        "reset",
        "restore",
        "revert",
        "rm",
        "stash",
        "switch",
        "tag",
        "update-ref",
        "worktree",
    ];
    let all = all.iter().map(|c| format!("Bash(git {c}*)"));
    all.chain(merges.iter().map(|c| format!("Bash(git {c})")))
        .collect()
}
