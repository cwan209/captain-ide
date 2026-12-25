//! The person writes to an agent whose run has ended (Luke 12/21: "Once a task is marked done, no
//! way to send message to it"). Its session is on disk, so the message resumes it.
//!
//! The task's state alone decides what the session may do, so the person can tell beforehand:
//! while the task is finished it only answers (a *follow-up*: read-only, and the task stays
//! finished); once the task is back to todo it works again, and is verified again. Nothing guesses
//! from the message's words whether it is a question or more work.

use std::path::Path;
use std::sync::Arc;

use captain_adapters::Origin;
use captain_core::domains::runs::RunListParams;
use captain_core::domains::tasks::SetLeaderParams;
use captain_core::{Run, RunRole, RunState, Task, TaskIntent, TaskPhase};
use captain_protocol::CaptainError;

use super::resume_again::Again;
use super::{Runs, conflict, lock, task_brief};
use crate::domains::git::worktrees::CatchUp;
use crate::domains::policies::typed_input::note_relayed_request;
use crate::run_control::{Resume, SendOutcome, StartRunRequest, StopOptions};

/// An idle follow-up is ended after this long: the next message resumes it again.
const FOLLOW_UP_IDLE_MS: i64 = 10 * 60_000;

const fn finished(i: TaskIntent) -> bool {
    matches!(i, TaskIntent::Done | TaskIntent::Cancelled)
}

/// Who a message is from, in the words the agent reads.
const fn author(origin: Origin) -> &'static str {
    match origin {
        Origin::User => "The person",
        _ => "Quoll",
    }
}

/// What the resumed session is told, with the message itself last.
fn note(task: &Task, role: RunRole, origin: Origin, text: &str) -> String {
    let who = author(origin);
    let id = &task.id;
    if finished(task.intent) {
        let state = task.intent.as_str();
        return format!(
            "[capi] This task is {state}. {who} has a message about it, below. Answer it here, in the language it is written in. This session is read-only: you cannot change files (the sandbox stops scripts too), commit, push or change the task, and the task stays {state}. If the message asks for changes, do not try to make them: say briefly what you would do, and that sending it with the button \"重新打开并发送\" (Reopen and send) under this terminal lets you do it.\n\n{who} writes:\n{text}"
        );
    }
    if task.phase == TaskPhase::Draft {
        return format!(
            "[capi] You plan this task again: it is still a draft, and the person has not approved a plan. Finish the plan, then submit it with `capi plan submit {id}`; `capi plan show {id}` shows what it already holds.\n\n{who} writes:\n{text}"
        );
    }
    let job = if role == RunRole::Leader {
        format!(
            "You lead this task again. Add a subtask for each piece of work the message asks for (`capi task new <title> --parent {id} --phase draft …`, then `capi plan approve` each new one: this task is approved already); Quoll starts them and has the task verified once they are done. If the message needs no work, answer it, then hand the task over as it is: `capi task set {id} --intent verify --expect-version <n>`."
        )
    } else {
        format!(
            "You are its worker again and may change files. Do what the message asks, commit it, then hand the task over to be verified: `capi task set {id} --intent verify --expect-version <n>` (`capi task get {id}` shows the version)."
        )
    };
    format!(
        "[capi] This task is open again (todo). If this session was read-only before, it no longer is. {job}\n\n{who} writes:\n{text}"
    )
}

/// What the agent is told about its branch, brought up to date before it works again.
pub(super) fn caught_up(up: &CatchUp, role: RunRole) -> String {
    match up {
        CatchUp::Merged(base) => format!(
            "[capi] Other work landed on {base} since this task was done: Quoll merged it into this branch."
        ),
        CatchUp::Conflicts(base, files) => {
            let who = if role == RunRole::Leader {
                "Give a subtask the job to run"
            } else {
                "Before anything else run"
            };
            let files = if files.is_empty() {
                String::new()
            } else {
                format!(" (conflicts in {})", files.join(", "))
            };
            format!(
                "[capi] Other work landed on {base} since this task was done, and it does not merge into this branch by itself{files}. {who} `git merge refs/heads/{base}`, keep both sides' work and commit: the branch cannot land otherwise."
            )
        }
    }
}

/// The first message of a new session, when the old one cannot be resumed.
pub(super) fn fresh_brief(brief: &str, id: &str, note: &str) -> String {
    format!(
        "{brief}\n\n## Read this first\n\nThe session that worked on this task could not be resumed, so you are a new one and its conversation is not in your context. Say so in one line when you answer. The brief above is what it was given; do not simply start on it. See what was done first: `capi task history {id}`, and the git log and files in this directory.\n\n{note}"
    )
}

impl Runs {
    /// A session that only answers about a finished task.
    #[must_use]
    pub fn is_follow_up(&self, run_id: &str) -> bool {
        lock(&self.st).follow_ups.contains(run_id)
    }

    /// `run.send` from the person or Captain. Beside the outcome: the run whose history says so.
    pub async fn send_or_resume(
        self: &Arc<Self>,
        r: &str,
        text: &str,
        origin: Origin,
    ) -> Result<(SendOutcome, String), CaptainError> {
        let run = self.get(r)?;
        let Some(task) = self.answers_for(&run)? else {
            let sent = self.send_with_tools(&run.id, text, origin).await?;
            return Ok((sent, run.id));
        };
        // One at a time: two quick messages must not resume one session twice.
        let _one = self.reviving.turn(&task.id).await;
        let same_role: Vec<Run> = self
            .list(&RunListParams {
                task_id: Some(task.id.clone()),
                limit: Some(200),
                ..RunListParams::default()
            })?
            .items
            .into_iter()
            .filter(|r| r.role == run.role && r.trial_id.is_none())
            // An agent from before the eval did not do the work that was picked.
            .filter(|r| run.trial_id.is_none() || r.created_at > run.created_at)
            .collect();
        // An older message box may name a run that others followed: resumed ones, a new session
        // where the old one was gone, or a worker the scheduler started after a reopen. The
        // message goes to the agent the task has now, else to the newest one that ended.
        let up = |r: &Run| r.state.is_live() || r.state == RunState::Queued;
        let mut last = same_role
            .iter()
            .max_by(|a, b| (up(a), &a.created_at).cmp(&(up(b), &b.created_at)))
            .cloned()
            .unwrap_or_else(|| run.clone());
        if up(&last) {
            // Right access for the task's state: the message goes to the running session. Else it
            // is a worker being stopped because the task just finished, or a read-only session of
            // a task that was reopened: it is resumed with the other access.
            if self.is_follow_up(&last.id) == finished(task.intent) {
                return Ok((self.send_up(&last.id, text, origin).await?, last.id));
            }
            let opts = StopOptions {
                finished: true,
                ..StopOptions::default()
            };
            last = self.stop_run(&last.id, opts).await?;
        }
        if let Some(busy) = same_role.iter().find(|r| r.id != last.id && up(r)) {
            return Err(conflict(format!(
                "run {} has ended and {} already has a {} running ({})",
                run.id,
                task.id,
                busy.role.as_str(),
                busy.id
            ))
            .with_hint(format!("send it to {}", busy.id)));
        }
        let note = note(&task, last.role, origin, text);
        self.revive(&last, &task, note, origin).await?;
        // The note of what the person said stays on the run they wrote to: said to the new one,
        // it would read as the person directing a session at work, which is never reminded to
        // hand its task over.
        Ok((SendOutcome::Queued, run.id))
    }

    /// A message to this run is a request to its reopened task, not a word to an agent at work.
    #[must_use]
    pub fn reopens(&self, r: &str) -> bool {
        self.get(r).is_ok_and(|run| {
            !run.state.is_live()
                && self
                    .answers_for(&run)
                    .is_ok_and(|t| t.is_some_and(|t| t.intent == TaskIntent::Todo))
        })
    }

    /// Puts such a request from Captain on the task, for its verifier. The person's own words are
    /// noted as they always are (`policies/typed_input.rs`).
    pub fn note_request(&self, r: &str, text: &str) {
        if let Ok(run) = self.get(r) {
            note_relayed_request(&self.store, &run, text);
        }
    }

    /// The task of a run that may be written to after it ended, if this message may do that.
    pub(super) fn answers_for(&self, run: &Run) -> Result<Option<Task>, CaptainError> {
        if !matches!(run.role, RunRole::Worker | RunRole::Leader) {
            return Ok(None);
        }
        let Some(id) = &run.task_id else {
            return Ok(None);
        };
        let task = self.store.query(|c| c.task_get(id))?.task.task;
        // Of an eval only the version that was picked is the task's work.
        if run.trial_id.is_some() && task.picked_run_id.as_ref() != Some(&run.id) {
            return Ok(None);
        }
        // A blocked task is paused by the person, one in verify is being judged: neither starts
        // an agent behind their back.
        // A draft has only its leader, which writes the plan: one that ended in the middle goes on
        // in its own conversation (exploratory test 12/23).
        let planning = task.phase == TaskPhase::Draft
            && run.role == RunRole::Leader
            && task.intent == TaskIntent::Todo;
        let open = task.archived_at.is_none()
            && task.phase == TaskPhase::Approved
            && (finished(task.intent) || task.intent == TaskIntent::Todo);
        let open = open || (planning && task.archived_at.is_none());
        Ok(open.then_some(task))
    }

    /// Best effort: the message goes out either way.
    pub(super) async fn catch_up(&self, task: &str) -> Option<CatchUp> {
        let w = self.worktrees.as_ref()?;
        w.catch_up(task).await.unwrap_or_else(|err| {
            tracing::warn!(task, error = %err, "could not bring a reopened branch up to date");
            None
        })
    }

    /// Resumes an ended run of `task`, or starts a new session in its place, with `note`.
    pub(super) async fn revive(
        self: &Arc<Self>,
        prev: &Run,
        task: &Task,
        mut note: String,
        origin: Origin,
    ) -> Result<(), CaptainError> {
        if self.opts.safe_mode {
            return Err(crate::dispatch::safe_mode(&self.rt().config));
        }
        if !finished(task.intent)
            && let Some(up) = self.catch_up(&task.id).await
        {
            note = format!("{}\n\n{note}", caught_up(&up, prev.role));
        }
        self.go_on_as_new(prev, task, note, origin).await
    }

    /// Its conversation can go on in a new process.
    pub(super) fn resumable(&self, run: &Run) -> bool {
        // An eval's agent had other rules, and its directory is gone once a version is picked.
        run.trial_id.is_none()
            && run.session_ref.is_some()
            && Path::new(&run.cwd).is_dir()
            && self
                .adapters
                .get(&run.adapter)
                .is_some_and(|a| a.capabilities().resume)
    }

    /// The same without a look at the task's branch.
    pub(super) async fn go_on_as_new(
        self: &Arc<Self>,
        prev: &Run,
        task: &Task,
        note: String,
        origin: Origin,
    ) -> Result<(), CaptainError> {
        let note = self.note_with_held(&prev.id, &note);
        let brief = task_brief(&task.title, &task.brief, &task.acceptance);
        let brief = fresh_brief(&brief, &task.id, &note);
        let mut req = StartRunRequest::new(&task.id, prev.role, brief, prev.model.clone());
        req.effort.clone_from(&prev.effort);
        req.follow_up = finished(task.intent);
        let resumable = self.resumable(prev);
        self.go_on_with(prev, req, note, origin, resumable)
            .await
            .map(drop)
    }

    /// Starts `req` in `prev`'s conversation, which hears `note`; when it is not `resumable`, or
    /// does not open, in a new one with the request's brief.
    pub(super) async fn go_on_with(
        self: &Arc<Self>,
        prev: &Run,
        mut req: StartRunRequest,
        note: String,
        origin: Origin,
        resumable: bool,
    ) -> Result<Run, CaptainError> {
        let brief = req.brief.clone();
        req.resume = resumable.then(|| Resume {
            from: prev.id.clone(),
            note: Some(note.clone()),
        });
        req.words = Some((note.clone(), origin));
        let next = self.start_run_as(req, "system", None).await?;
        self.held_passed_on(&prev.id);
        tracing::info!(
            from = prev.id,
            to = next.id,
            resumable,
            "ended run written to"
        );
        self.lead(&next);
        if resumable {
            lock(&self.st).written_to.insert(next.id.clone());
            if next.state == RunState::Exited {
                self.resume_failed(next.clone(), brief, Vec::new()).await;
            } else {
                let deadline = self.rt.clock.now_ms() + self.opts.resume_grace_ms;
                lock(&self.st)
                    .resuming
                    .insert(next.id.clone(), (deadline, Again::new(brief, note)));
            }
        } else {
            self.note_new_agent(&next);
        }
        Ok(next)
    }

    /// Records a leader's new run on its task at once, so the task page shows its terminal.
    pub(super) fn lead(&self, run: &Run) {
        let (RunRole::Leader, Some(task)) = (run.role, &run.task_id) else {
            return;
        };
        let p = SetLeaderParams {
            id: task.clone(),
            run_id: run.id.clone(),
        };
        if let Err(err) = self
            .store
            .command_as("system", |c, ctx| c.task_set_leader(ctx, &p))
        {
            tracing::warn!(task, error = %err, "could not record a resumed leader");
        }
    }

    /// Ends follow-ups nobody wrote to for a while: an idle Claude still holds memory.
    pub(super) fn end_idle_follow_ups(&self) {
        let ids: Vec<String> = lock(&self.st).follow_ups.iter().cloned().collect();
        let now = self.rt.clock.now_ms();
        for id in ids {
            let Ok(run) = self.get(&id) else { continue };
            let since = run
                .last_signal_at
                .as_deref()
                .and_then(crate::clock::ms_from_iso)
                .unwrap_or(now);
            if run.state != RunState::Idle || run.taken_over || now - since < FOLLOW_UP_IDLE_MS {
                continue;
            }
            let Some(me) = self.me() else { return };
            tokio::spawn(async move {
                let opts = StopOptions {
                    finished: true,
                    ..StopOptions::default()
                };
                if let Err(err) = me.stop_run(&id, opts).await {
                    tracing::warn!(run = id, error = %err, "could not end an idle follow-up");
                }
            });
        }
    }
}
