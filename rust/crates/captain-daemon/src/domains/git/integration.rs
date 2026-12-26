//! Keeps each tree's integration branch current (§19.3): a subtask that becomes done is merged into
//! its parent's branch at once, so the leader's worktree shows the result and the next subtask is
//! cut from it. A run that stops or goes idle has its task's commits recorded.
//!
//! A done subtask whose branch conflicts with its parent's goes back to a worker, which merges the
//! parent's branch into its own, resolves, and hands it over again (Luke 12/17, PR #158: workers
//! fix conflicts, they don't stop at them). Anything else, or a conflict that keeps coming back,
//! is an ask.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_core::{AskKind, CreateAskParams, Run, Task, TaskIntent};
use captain_protocol::{AskReason, CaptainError};

use super::send_back::{SendBack, after_conflict, logged};
use super::worktrees::{MergeProblem, Worktrees};
use crate::archiving::Held;
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::asks::Asks;
use crate::domains::heard::Heard;
use crate::domains::tasks::decided::halted_after;
use crate::events::Committed;
use crate::run_control::{RunChanged, short_id};
use crate::runtime::Runtime;
use crate::store::Store;

mod hand_on;
mod in_its_merge;
mod not_merged;
mod on_commit;
mod parts;
mod stacked;
use stacked::Above;

/// How often a conflicting subtask goes back to a worker before a person or leader is asked.
/// Two: one fix, and one more for a sibling that landed while the first fix was being verified.
pub const MAX_CONFLICT_FIXES: usize = 2;
/// The task note that records each send-back; counting them bounds the retries across restarts.
pub(crate) const CONFLICT_NOTE: &str = "merge conflict:";

/// What a conflict card says in either form: how one from before cards had a reason is known.
const DOES_NOT_MERGE: &str = "\" does not merge into ";
/// Where a conflicting subtask's branch belongs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Onto {
    /// Its parent's branch.
    Parent,
    /// Its own PR, beside those of the other subtasks (`pr_units.rs`).
    OwnPr,
    /// Its own PR, stacked on that of `MergeProblem::into`.
    Stacked,
}

const OWN_PR: &str = ") has its own PR, and it conflicts with another finished subtask";

const ON_PR: &str = ") is stacked on the PR of ";

/// A card that asks which of two subtasks' PRs goes first: `ship/stack.rs` closes it once one did.
pub(super) fn asks_for_order(a: &captain_core::Ask) -> bool {
    a.kind == AskKind::Stuck && a.author == "system" && a.body.contains(OWN_PR)
}

/// A card about a finished subtask with its own PR whose work conflicts with another's: the whole
/// is not checked before it is settled (`scheduler/not_joined.rs`).
pub(crate) fn pr_conflicts(a: &captain_core::Ask) -> bool {
    asks_for_order(a)
        || (a.kind == AskKind::Stuck && a.author == "system" && a.body.contains(ON_PR))
}

pub struct Integration {
    pub(super) rt: Arc<Runtime>,
    pub(super) store: Arc<Store>,
    pub(super) worktrees: Arc<Worktrees>,
    asks: Arc<Asks>,
    /// How long to wait for a finished task's worker to stop before resuming its session.
    pub stop_wait: Duration,
    subs: Mutex<Vec<Subscription>>,
    looks: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Moved tasks whose work was brought along.
    pub(super) brought: Heard,
    /// Tasks whose agent is in a merge of its own, and the finished subtasks that wait for it.
    waiting: Mutex<HashMap<String, Held>>,
}

impl std::fmt::Debug for Integration {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Integration").finish_non_exhaustive()
    }
}

impl Integration {
    #[must_use]
    pub fn new(
        rt: Arc<Runtime>,
        store: Arc<Store>,
        worktrees: &Arc<Worktrees>,
        asks: Arc<Asks>,
    ) -> Arc<Self> {
        let brought = Heard::named(&rt.config.home, "moved-heard.json");
        let me = Arc::new(Self {
            rt,
            brought,
            store,
            worktrees: Arc::clone(worktrees),
            asks,
            stop_wait: Duration::from_secs(15),
            subs: Mutex::default(),
            looks: Mutex::default(),
            waiting: Mutex::default(),
        });
        let weak = Arc::downgrade(&me);
        worktrees.set_on_merge_problem(Arc::new(move |p: &MergeProblem| {
            if let Some(me) = weak.upgrade() {
                let p = p.clone();
                let held = me.rt.joining.hold(vec![p.task_id.clone()]);
                tokio::spawn(async move {
                    me.on_problem(p).await;
                    drop(held);
                });
            }
        }));
        me
    }

    fn on_committed(self: &Arc<Self>, batch: &Committed) {
        self.on_moved(batch);
        if self.rt.config.flag(hand_on::BY_ITSELF) {
            self.on_checked(batch);
        }
        let done = finished(batch);
        if done.is_empty() {
            return;
        }
        let me = Arc::clone(self);
        let held = me.rt.joining.hold(done.clone());
        tokio::spawn(async move {
            for id in &done {
                if let Err(e) = me.close_solved_by_hand(id).await {
                    tracing::warn!(task = id, error = %e, "could not close the conflict cards of a finished task");
                }
            }
            let mut parents: Vec<String> = Vec::new();
            for id in done {
                if let Ok(Some(p)) = me
                    .store
                    .query(|c| c.task_get(&id))
                    .map(|t| t.task.task.parent_id)
                    && !parents.contains(&p)
                {
                    parents.push(p);
                }
            }
            for parent in parents {
                me.integrate(&parent).await;
            }
            drop(held);
        });
    }

    fn on_run_changed(self: &Arc<Self>, run: &Run) {
        let Some(task_id) = run.task_id.clone() else {
            return;
        };
        self.go_on(run);
        if run.state != captain_core::RunState::Idle && !run.state.is_terminal() {
            return;
        }
        let me = Arc::clone(self);
        let run_id = run.id.clone();
        tokio::spawn(async move {
            if let Err(e) = me.worktrees.scan_commits(&task_id, Some(&run_id)).await {
                tracing::warn!(task = task_id, error = %e, "could not scan a task's commits");
            }
        });
    }

    async fn on_problem(&self, p: MergeProblem) {
        // The person cancelled or paused the tree while git was merging. An agent started now would
        // work on it all the same (exploratory C21, 12/23). A paused tree meets this again when it
        // goes on: it is not verified without this subtask's work.
        let halted = self.store.query(|c| halted_after(c, &p.task_id, ""));
        if halted.unwrap_or_else(|e| {
            tracing::warn!(task = p.task_id, error = %e, "could not tell whether the tree of a merge problem goes on");
            false
        }) {
            self.worktrees.report_again(&p.task_id);
            return;
        }
        let p = match self.in_part(&p).await {
            Ok(Some(p)) => p,
            Ok(None) => return,
            Err(e) => {
                tracing::warn!(task = p.task_id, error = %e, "could not look for the PR a part's conflict is about");
                p
            }
        };
        // Its branch is its own PR (`pr_units.rs`): the usual fix, merging the parent's branch in,
        // would put every other subtask's work into that PR. How to order them is a decision.
        let unit = self
            .store
            .query(|c| c.task_get(&p.task_id))
            .and_then(|t| self.worktrees.is_pr_unit(&t.task.task))
            .unwrap_or(false);
        let (p, onto) = if !unit {
            (p, Onto::Parent)
        } else if p.conflicts.is_empty() {
            (p, Onto::OwnPr)
        } else {
            match self.above(&p).await {
                Ok(Above::Conflicts(upper)) => (upper, Onto::Stacked),
                Ok(Above::Busy) => {
                    self.worktrees.report_again(&p.task_id);
                    return;
                }
                Ok(Above::Settled) => return,
                Ok(Above::Nothing) => (p, Onto::OwnPr),
                Err(e) => {
                    tracing::warn!(task = p.task_id, error = %e, "could not look at the PRs stacked on a conflicting one");
                    (p, Onto::OwnPr)
                }
            }
        };
        if !p.conflicts.is_empty() && onto != Onto::OwnPr {
            match self.send_back(&p, onto).await {
                Ok(true) => return,
                Ok(false) => {}
                Err(e) => {
                    tracing::warn!(task = p.task_id, error = %e, "could not send a conflicting task back to a worker");
                }
            }
        }
        if let Err(e) = self.ask(&p, onto) {
            tracing::error!(task = p.task_id, error = %e, "could not report a merge problem");
        }
    }

    async fn send_back(&self, p: &MergeProblem, onto: Onto) -> Result<bool, CaptainError> {
        let task = self.store.query(|c| c.task_get(&p.task_id))?.task.task;
        if task.intent != TaskIntent::Done || task.archived_at.is_some() {
            return Ok(false);
        }
        let tries = self.conflict_fixes(&task.id)?;
        if tries >= MAX_CONFLICT_FIXES {
            return Ok(false);
        }
        let files = p.conflicts.join(", ");
        let log = format!(
            "{CONFLICT_NOTE} {} does not merge into {} ({files}); sent back to a worker to resolve ({} of {MAX_CONFLICT_FIXES})",
            p.branch,
            p.into,
            tries + 1
        );
        let back = SendBack {
            rt: &self.rt,
            store: &self.store,
            stop_wait: self.stop_wait,
        };
        let run = back
            .send(&task, log, &conflict_note(&task, p, onto))
            .await?;
        tracing::info!(
            task = task.id,
            into = p.into,
            run = run.id,
            "conflicting subtask sent back to a worker"
        );
        Ok(true)
    }

    fn conflict_fixes(&self, task_id: &str) -> Result<usize, CaptainError> {
        let mark = format!("note: {CONFLICT_NOTE}");
        let logged = logged(&self.store, task_id)?;
        Ok(logged.iter().filter(|t| t.starts_with(&mark)).count())
    }

    fn ask(&self, p: &MergeProblem, onto: Onto) -> Result<(), CaptainError> {
        let task = self.store.query(|c| c.task_get(&p.task_id))?.task.task;
        // Cancelled or taken up again while git was asked: there is nothing to decide now.
        if task.intent != TaskIntent::Done || task.archived_at.is_some() {
            return Ok(());
        }
        let what = if p.conflicts.is_empty() {
            format!(
                "git said: {}",
                p.detail.chars().take(500).collect::<String>()
            )
        } else {
            format!("conflicts in {}", p.conflicts.join(", "))
        };
        let tried = self.conflict_fixes(&p.task_id)?;
        let after = if tried > 0 {
            format!(" A worker already tried to resolve it {tried} time(s).")
        } else {
            String::new()
        };
        let body = match onto {
            Onto::OwnPr => format!(
                "\"{}\" (branch {}{OWN_PR} of this plan: {what}. Whichever of the two PRs merges second will conflict on GitHub. Pick which goes first, record it (`capi task block <first> {short}`), reopen this one (`capi task set {short} --intent todo --expect-version <v>`) and tell its worker to merge the first one's branch into its own and resolve the conflict; its PR then contains both. Until then {}, where Quoll collects the whole plan's work for the last check, lacks this subtask.",
                task.title,
                p.branch,
                p.into,
                short = short_id(&p.task_id)
            ),
            Onto::Stacked => format!(
                "\"{}\" (branch {}{ON_PR}{}, which was changed since, and the two conflict: {what}.{after} The order is settled: reopen this one (`capi task set {} --intent todo --expect-version <v>`) and tell its worker to run `git merge {}` and resolve it. Never merge this one into the one below it.",
                task.title,
                p.branch,
                p.into,
                short_id(&p.task_id),
                p.into
            ),
            Onto::Parent => format!(
                "\"{}{DOES_NOT_MERGE}{} (branch {}): {what}.{after} Tasks cut from {} now will not have this work. Restart its worker with what to keep (`capi run start {}` after reopening it), or resolve it by hand; it merges on the next finish.",
                task.title,
                p.into,
                p.branch,
                p.into,
                short_id(&p.task_id)
            ),
        };
        // After a restart the daemon meets the same conflict anew: a card more each time, seven of
        // them on a Mac (12/23). One card a subtask, and it says how things are now.
        let open = self.conflict_cards(Some(&p.task_id))?;
        if open.iter().any(|a| a.text() == body) {
            return Ok(());
        }
        self.close(open, "the conflict changed")?;
        let cp = CreateAskParams {
            goes_on_with: None,
            options: Vec::new(),
            reason: Some(AskReason::MergeConflict),
            kind: Some(AskKind::Stuck),
            task_id: Some(p.task_id.clone()),
            route_to: Some(self.asks.route_for(&p.task_id)?),
            body,
            run_id: None,
            request_id: None,
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &cp))?;
        Ok(())
    }
}

impl Domain for Integration {
    fn name(&self) -> &'static str {
        "integration"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        reg.method("task.handOn", move |p: hand_on::Params, _: Call| {
            let me = Arc::clone(&self);
            async move { me.hand_on(&p).await }
        })
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let a = Arc::clone(&self);
        let b = Arc::clone(&self);
        let subs = vec![
            self.rt.bus.on(move |c: &Committed| a.on_committed(c)),
            self.rt.bus.on(move |r: &RunChanged| b.on_run_changed(&r.0)),
        ];
        *self.subs.lock().unwrap_or_else(PoisonError::into_inner) = subs;
        if self.rt.config.flag(hand_on::BY_ITSELF) {
            let looks = self.look_for_commits();
            *self.looks.lock().unwrap_or_else(PoisonError::into_inner) = Some(looks);
        }
        if let Err(e) = self.catch_up_moved() {
            tracing::warn!(error = %e, "could not look for moved tasks whose work stayed behind");
        }
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        let looks = self
            .looks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .take();
        if let Some(looks) = looks {
            looks.abort();
        }
        Box::pin(async {})
    }
}

/// What the worker is told: the conflict, and that resolving it is its job.
fn conflict_note(task: &Task, p: &MergeProblem, onto: Onto) -> String {
    let why = if onto == Onto::Stacked {
        (
            "the branch its PR is stacked on,",
            "that one was changed since",
        )
    } else {
        ("its parent's branch", "other work landed there first")
    };
    [
        format!(
            "[capi] Task {} \"{}\" was done, but its branch {} no longer merges with {} {}: {}. Conflicts in: {}. The task is open again; resolving this is your job.",
            short_id(&task.id),
            task.title,
            p.branch,
            why.0,
            p.into,
            why.1,
            p.conflicts.join(", ")
        ),
        format!("1. In this directory run `git merge {}`.", p.into),
        format!(
            "2. Fix every conflicted file so both sides' work survives (see what landed with `git log {b}..{i}` and `git diff {b}...{i}`), remove the markers, `git add` the files and `git commit --no-edit`. Never `git merge --abort` and leave it.",
            b = p.branch,
            i = p.into
        ),
        format!(
            "3. {} The merge is verified, and the task merged when it is done.",
            after_conflict(&task.id)
        ),
        "Ask (`capi ask create`) only if the two sides truly contradict each other and you cannot tell which one is right.".to_owned(),
    ]
    .join("\n")
}

/// Tasks that just became done (the payload holds only the changed fields).
pub(crate) fn finished(batch: &Committed) -> Vec<String> {
    became(batch, "done")
}

fn became(batch: &Committed, intent: &str) -> Vec<String> {
    batch
        .0
        .iter()
        .filter(|e| e.json.get("type").and_then(|v| v.as_str()) == Some("task.updated"))
        .filter(|e| {
            e.json
                .pointer("/payload/after/intent")
                .and_then(|v| v.as_str())
                == Some(intent)
        })
        .map(|e| e.entity_id.clone())
        .collect()
}

#[cfg(test)]
mod tests;
