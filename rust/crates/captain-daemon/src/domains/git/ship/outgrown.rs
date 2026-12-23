//! News about the PR of a task that is done: it conflicts with its base, or its CI fails. A task's
//! PR opens when the task is done, and from then on nobody owned it: the person got a card with no
//! button, whose answer reached no one (real use, 12/23). It is the work of the task's agent, as
//! while the task was open (Luke 12/17): what git can merge is merged here, the rest reopens the
//! task and goes to its agent. The person is asked when that did not help.

use std::path::Path;
use std::sync::PoisonError;

use captain_core::{RunRole, Task, TaskIntent};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::landing::STOP_WAIT;
use super::{ShipTrees, auto_pr};
use crate::config::DaemonConfig;
use crate::domains::git::send_back::{SendBack, logged};
use crate::domains::git::worktrees::{Restacked, branch_of};
use crate::domains::subscriptions::pr_links::task_of_branch;
use crate::domains::subscriptions::service::Observed;
use crate::domains::workspace_config::PullRequestMode;
use crate::run_control::short_id;
use crate::store::Store;

/// How often an agent gets one kind of trouble before the person is asked.
const MAX_FIXES: usize = 2;
/// Starts the note of each time, before the kind of trouble.
const BACK_NOTE: &str = "its PR needs work:";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Trouble {
    Conflict,
    Ci,
}

impl Trouble {
    fn of(kind: &str) -> Option<Self> {
        match kind {
            "pr.conflict" => Some(Self::Conflict),
            "pr.ci_failed" => Some(Self::Ci),
            _ => None,
        }
    }

    const fn word(self) -> &'static str {
        match self {
            Self::Conflict => "conflict",
            Self::Ci => "CI",
        }
    }
}

pub(super) fn is_trouble(kind: &str) -> bool {
    Trouble::of(kind).is_some()
}

/// The finished task whose PR `o` is about, when shipping looks after it: the subscriptions then
/// leave it alone. Without automatic PRs nothing pushes a reopened task's work, so the person hears
/// about it as before.
pub fn looks_after(config: &DaemonConfig, store: &Store, o: &Observed) -> Option<Task> {
    Trouble::of(&o.change.kind)?;
    let head = o.change.data.get("headRef").and_then(Value::as_str)?;
    let id = task_of_branch(head)?;
    if auto_pr(config) == PullRequestMode::Off {
        return None;
    }
    let task = store.query(|c| c.task_get(id)).ok()?.task.task; // Else another home's task.
    let ours = task.intent == TaskIntent::Done && task.archived_at.is_none();
    ours.then_some(task)
}

impl ShipTrees {
    pub(super) async fn on_trouble(&self, o: &Observed) -> Result<(), CaptainError> {
        let (Some(trouble), Some(task)) = (
            Trouble::of(&o.change.kind),
            looks_after(&self.rt.config, &self.store, o),
        ) else {
            return Ok(());
        };
        self.settled(&task.id).await;
        if !self
            .in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(task.id.clone())
        {
            return self.ask_about(&task, o, "");
        }
        let out = self.mend(&task, trouble, o).await;
        self.in_flight
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&task.id);
        out.or_else(|e| self.ask_about(&task, o, &format!(" {}", e.body.message)))
    }

    async fn mend(&self, task: &Task, trouble: Trouble, o: &Observed) -> Result<(), CaptainError> {
        let Some(rec) = self.store.query(|c| c.worktree_for_task(&task.id))? else {
            return self.ask_about(task, o, "");
        };
        let repo = Path::new(&rec.repo);
        let base = self.base_of(task, repo).await?.branch;
        let what = match trouble {
            Trouble::Ci => "its CI fails".to_owned(),
            Trouble::Conflict => {
                let onto = format!("refs/remotes/origin/{base}");
                let own = base == self.worktrees.default_branch(repo).await;
                let merged = if own {
                    self.worktrees.follow(repo, task, &onto).await?
                } else {
                    Restacked::Conflicts(Vec::new())
                };
                match merged {
                    // GitHub does not try as hard as git here does.
                    Restacked::Done => {
                        let branch = branch_of(&task.id);
                        self.push_branch(repo, &branch).await.map_err(|why| {
                            CaptainError::new(captain_protocol::ErrorCode::Conflict, why)
                        })?;
                        return self.note(
                            &task.id,
                            format!(
                                "Its PR conflicted with {base}: merged {base} in and pushed. The two together were not verified again."
                            ),
                        );
                    }
                    Restacked::Conflicts(files) if files.is_empty() => {
                        format!("it conflicts with {base}")
                    }
                    Restacked::Conflicts(files) => {
                        format!("it conflicts with {base} in {}", files.join(", "))
                    }
                    Restacked::Busy(why) => return self.ask_about(task, o, &format!(" {why}")),
                }
            }
        };
        let now = self.store.query(|c| c.task_get(&task.id))?.task.task;
        if now.intent != TaskIntent::Done || now.archived_at.is_some() {
            return Ok(());
        }
        let mark = format!("{BACK_NOTE} {}:", trouble.word());
        let logged_mark = format!("note: {mark}");
        let tries = logged(&self.store, &task.id)?
            .iter()
            .filter(|t| t.starts_with(&logged_mark))
            .count();
        if tries >= MAX_FIXES {
            let more = format!(" An agent already tried to fix it {tries} times.");
            return self.ask_about(task, o, &more);
        }
        let back = SendBack {
            rt: &self.rt,
            store: &self.store,
            stop_wait: STOP_WAIT,
        };
        let log = format!(
            "{mark} {what}; sent back to its agent ({} of {MAX_FIXES})",
            tries + 1
        );
        let note = agent_note(&now, back.role(&now)?, trouble, &base, &what, o);
        let run = back.send(&now, log, &note).await?;
        tracing::info!(
            task = task.id,
            run = run.id,
            what,
            "PR of a finished task sent back"
        );
        Ok(())
    }

    fn ask_about(&self, task: &Task, o: &Observed, more: &str) -> Result<(), CaptainError> {
        self.ask_offering(
            task,
            &format!(
                "Its PR needs you: {}.{more} Reopen the task and say what to do, or fix the PR yourself.\n{}",
                o.change.summary,
                o.url()
            ),
            &[],
        )
    }
}

fn agent_note(
    task: &Task,
    role: RunRole,
    trouble: Trouble,
    base: &str,
    what: &str,
    o: &Observed,
) -> String {
    let id = &task.id;
    let at = format!("refs/remotes/origin/{base}");
    let fix = match trouble {
        Trouble::Conflict => format!(
            "Run `git fetch origin {base}` and `git merge {at}`, fix every conflicted file so that both sides' work survives (see what landed with `git log HEAD..{at}` and `git diff HEAD...{at}`), remove the markers, `git add` the files and `git commit --no-edit`. Never `git merge --abort` and leave it, and never force a push."
        ),
        Trouble::Ci => format!(
            "Find out which check fails and why ({}), fix the cause here and commit. If the failure has nothing to do with this task's change, change nothing and say so in the evidence.",
            o.detail_hint()
        ),
    };
    let job = if role == RunRole::Leader {
        format!(
            "Add one subtask for it (`capi task new <title> --parent {id} --phase draft …`, then `capi plan approve` the new one: this task is approved already) with this brief: \"{fix}\""
        )
    } else {
        format!(
            "{fix} Then run the task's checks again, log evidence, and hand it over: `capi task set {id} --intent verify --expect-version <version from capi task get>`."
        )
    };
    format!(
        "[captain] Task {} \"{}\" was done and verified, but its PR is not ready to merge: {what}. {} The task is open again; resolving this is your job. {job} Captain updates the PR when it is done.\n\nAsk (`capi ask create`) only if you cannot tell what is right.",
        short_id(id),
        task.title,
        o.url()
    )
}
