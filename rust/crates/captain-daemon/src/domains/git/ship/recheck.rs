//! Captain merged the default branch, or a PR below, into the open PR of a finished task by itself.
//! Where the repository has no CI nothing ran on the two together: the person had read "all done,
//! checked", merged the PR, and its tests were red on main (round 8 with real Claude, 12/24). There
//! the task is checked once more. It stays done meanwhile, and nobody hears of a check that passes;
//! what fails goes back to its agent.

use std::path::Path;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use captain_core::{Core, Task, TaskIntent, VerdictResult, VerdictStage};
use captain_protocol::CaptainError;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::ShipTrees;
use super::landing::STOP_WAIT;
use super::late::CheckAgain;
use crate::domains::git::send_back::SendBack;
use crate::domains::sources::pr_checks::{checks_seen, has_checks};
use crate::domains::verify::service::findings::nothing_failed;
use crate::events::Committed;

/// Ends the note of a merge Captain made in a finished task's branch.
pub(in crate::domains) const UNCHECKED: &str = "The two together were not verified again.";
const CHECKING: &str = "Checked again together with what was merged in: this repository has no CI";
/// Captain reads it too (`captain/service/recheck_news.rs`).
pub(in crate::domains) const BROKEN: &str = "no longer passes with what was merged in";
/// Follows [`BROKEN`] when the person merged the PR before that was known.
pub(in crate::domains) const TOO_LATE: &str = ", and its PR is merged already";
/// Several PRs merged in a row are one check.
const QUIET_MS: i64 = 60_000;
const TICK: Duration = Duration::from_secs(5);
/// How often its agent gets it before the person is asked.
const MAX_FIXES: usize = 2;

/// Something was merged into a finished task's branch: a check under way is of what is gone.
#[derive(Debug, Clone)]
pub struct MergedIn(pub String);

/// The check after such a merge failed.
#[derive(Debug, Clone)]
pub struct Broke {
    pub task: String,
    /// What failed, as the verifier wrote it.
    pub why: String,
}

/// A check that is due. Kept until it has a result: a daemon that stops first leaves it to the next.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Due {
    at_ms: i64,
    #[serde(skip)]
    begun: bool,
}

fn is_merge(text: &str) -> bool {
    text.starts_with("note: ") && text.ends_with(UNCHECKED)
}

/// Whether something was merged into the task's branch since its last check ended.
pub(in crate::domains) fn unchecked(c: &Core, task_id: &str) -> Result<bool, CaptainError> {
    let past = c.task_past(task_id)?;
    let Some(merged) = past.iter().rfind(|i| is_merge(&i.text)) else {
        return Ok(false);
    };
    let verdicts = c.verdict_list(task_id)?;
    Ok(!verdicts
        .iter()
        .any(|v| v.stage == VerdictStage::Verifier && v.created_at > merged.ts))
}

/// Whether the finished task, or a part of it with a PR of its own, waits for such a check.
pub(in crate::domains) fn pending(c: &Core, task_id: &str) -> Result<bool, CaptainError> {
    let nodes = c.task_nodes()?;
    let parts = nodes
        .values()
        .map(|n| &n.task)
        .filter(|t| t.parent_id.as_deref() == Some(task_id) && t.archived_at.is_none());
    for id in std::iter::once(task_id).chain(parts.map(|t| t.id.as_str())) {
        if unchecked(c, id)? && !checks_seen(c, id)? {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Whether the check that just ended was one of these, not one the person asked for.
pub(in crate::domains) fn was_recheck(c: &Core, task_id: &str) -> Result<bool, CaptainError> {
    let past = c.task_past(task_id)?;
    let begun = past.iter().rfind(|i| {
        i.text
            .strip_prefix("note: ")
            .is_some_and(|t| t.starts_with(CHECKING))
    });
    let Some(begun) = begun else {
        return Ok(false);
    };
    let since = c
        .verdict_list(task_id)?
        .iter()
        .filter(|v| v.stage == VerdictStage::Verifier && v.created_at > begun.ts)
        .count();
    Ok(since <= 1)
}

/// What the last of these checks found wrong, when nobody was told.
fn unheard(c: &Core, task_id: &str) -> Result<Option<String>, CaptainError> {
    if !was_recheck(c, task_id)? {
        return Ok(None);
    }
    let last = c
        .verdict_list(task_id)?
        .into_iter()
        .find(|v| v.stage == VerdictStage::Verifier);
    let Some(last) = last.filter(|v| v.result != VerdictResult::Pass && !nothing_failed(v)) else {
        return Ok(None);
    };
    let told = c
        .task_past(task_id)?
        .iter()
        .any(|i| i.ts >= last.created_at && i.text.contains(BROKEN));
    Ok((!told).then_some(last.summary))
}

impl ShipTrees {
    /// Bus listener, under the store lock: only notes what to look at.
    pub(super) fn hear_merges(&self, batch: &Committed) {
        if !self.rt.config.flag("CAPTAIN_AUTO_VERIFY") {
            return;
        }
        for e in batch.0.iter() {
            let text = e.json.pointer("/payload/text").and_then(Value::as_str);
            if e.json.get("type").and_then(Value::as_str) == Some("task.logged")
                && e.json.get("actor").and_then(Value::as_str) == Some("system")
                && text.is_some_and(|t| t.ends_with(UNCHECKED))
            {
                let due = Due {
                    at_ms: self.rt.clock.now_ms() + QUIET_MS,
                    begun: false,
                };
                self.rechecks.set(&e.entity_id, due);
                let (rt, id) = (Arc::clone(&self.rt), e.entity_id.clone());
                tokio::spawn(async move { rt.bus.emit(&MergedIn(id)) });
            }
        }
    }

    pub(super) fn watch_rechecks(self: &Arc<Self>) {
        self.rechecks.load();
        let me = Arc::downgrade(self);
        let shutdown = self.rt.shutdown.clone();
        let mut advanced = self.rt.clock.advanced();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(TICK);
            tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
            loop {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    _ = tick.tick() => {}
                    r = advanced.changed() => if r.is_err() { break },
                }
                let Some(me) = me.upgrade() else { break };
                for (id, due) in me.rechecks.all() {
                    if me.rt.clock.now_ms() < due.at_ms {
                        continue;
                    }
                    if let Err(e) = me.recheck(&id, &due).await {
                        tracing::warn!(task = id, error = %e, "could not check a merged branch again");
                        if !me.rt.shutdown.is_cancelled() {
                            me.rechecks.forget(&id);
                        }
                    }
                }
            }
        });
    }

    async fn recheck(&self, id: &str, due: &Due) -> Result<(), CaptainError> {
        let (task, open) = self
            .store
            .query(|c| Ok((c.task_get(id)?.task.task, unchecked(c, id)?)))?;
        if !open || task.intent != TaskIntent::Done || task.archived_at.is_some() {
            // Begun by a daemon that stopped between the verdict and what follows from it.
            if !due.begun
                && let Some(why) = self.store.query(|c| unheard(c, id))?
            {
                let task = id.to_owned();
                self.on_broke(&Broke { task, why }).await?;
            }
            self.rechecks.forget(id);
            return Ok(());
        }
        if due.begun {
            return Ok(());
        }
        if !self.wants_check(&task).await? {
            self.rechecks.forget(id);
            return Ok(());
        }
        // A merge heard of in between starts the wait anew.
        let mut mine = false;
        self.rechecks.update(|m| {
            if let Some(d) = m.get_mut(id).filter(|d| *d == due) {
                d.begun = true;
                mine = true;
            }
        });
        if mine {
            self.note(id, format!("{CHECKING}."))?;
            self.rt.bus.emit(&CheckAgain(id.to_owned()));
        }
        Ok(())
    }

    /// Only work that had passed, whose PR can still be merged or was, and that no CI runs on. A PR
    /// merged within the wait brought the two together to the default branch: nothing else tells.
    async fn wants_check(&self, task: &Task) -> Result<bool, CaptainError> {
        if !self.passed(&task.id)? || self.store.query(|c| checks_seen(c, &task.id))? {
            return Ok(false);
        }
        let Some(rec) = self.store.query(|c| c.worktree_for_task(&task.id))? else {
            return Ok(false);
        };
        let repo = Path::new(&rec.repo);
        if has_checks(repo) || has_checks(Path::new(&rec.path)) {
            return Ok(false);
        }
        // The PR was open when the merge went into it. A GitHub that gives no answer now, or not to
        // this login, is no reason to drop the check: nobody would hear that the two do not fit.
        Ok(match self.pr_state(repo, &task.id).await {
            Ok(state) => state.is_none_or(|s| s != "CLOSED"),
            Err(e) => {
                tracing::warn!(task = task.id, error = %e, "checking a merged branch without knowing its PR");
                true
            }
        })
    }

    async fn pr_state(&self, repo: &Path, id: &str) -> Result<Option<String>, CaptainError> {
        let branch = self.worktrees.branch_of(id);
        Ok(self.last_pr(repo, &branch).await?.map(|p| p.state))
    }

    /// Whether the PR of `id` is merged. Not known: taken as open, the wait costs nothing.
    async fn is_merged(&self, id: &str) -> bool {
        let Ok(Some(rec)) = self.store.query(|c| c.worktree_for_task(id)) else {
            return false;
        };
        let state = self.pr_state(Path::new(&rec.repo), id).await;
        matches!(state, Ok(Some(s)) if s == "MERGED")
    }

    pub(super) async fn on_broke(&self, b: &Broke) -> Result<(), CaptainError> {
        let task = self.store.query(|c| c.task_get(&b.task))?.task.task;
        if task.intent != TaskIntent::Done || task.archived_at.is_some() {
            return Ok(());
        }
        let merged = self.is_merged(&task.id).await;
        let late = if merged { TOO_LATE } else { "" };
        let past = self.store.query(|c| c.task_past(&task.id))?;
        let tries = past.iter().filter(|i| i.text.contains(BROKEN)).count();
        if tries < MAX_FIXES {
            let back = SendBack {
                rt: &self.rt,
                store: &self.store,
                stop_wait: STOP_WAIT,
            };
            let id = &task.id;
            let log = format!(
                "It {BROKEN}{late}; sent back to its agent ({} of {MAX_FIXES})",
                tries + 1
            );
            let note = format!(
                "[captain] Task {id} \"{}\" was done and verified. Then Captain merged other work into its branch, without a conflict, and the two together fail:\n{}\n\nThe task is open again; mending this is your job. See what came in with `git log -m --first-parent`, keep what both sides meant, run the task's checks, commit, log evidence, and hand it over: `capi task set {id} --intent verify --expect-version <version from capi task get>`. {}\n\nAsk (`capi ask create`) only if the two sides truly contradict each other and you cannot tell which one is right.",
                task.title,
                b.why,
                if merged {
                    "Its PR is merged already, so the default branch fails the same way: Captain opens a new PR when you are done."
                } else {
                    "Captain updates the PR when it is done."
                }
            );
            match back.send(&task, log, &note).await {
                Ok(_) => return Ok(()),
                Err(e) => {
                    tracing::warn!(task = task.id, error = %e, "could not send a task back to its agent");
                }
            }
        }
        self.ask_offering(
            &task,
            &format!(
                "Its PR {BROKEN}{}. Reopen the task and say what to do.\n{}",
                if merged {
                    ". It is merged already, so the default branch fails too"
                } else {
                    ", so do not merge it yet"
                },
                b.why
            ),
            &[],
        )
    }

    pub(super) fn hear_broken(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let sub = self.rt.bus.on(move |b: &Broke| {
            let (Some(me), b) = (me.upgrade(), b.clone()) else {
                return;
            };
            tokio::spawn(async move {
                if let Err(e) = me.on_broke(&b).await {
                    tracing::error!(task = b.task, error = %e, "nobody was told that a merged branch is broken");
                }
            });
        });
        *self
            .broke_sub
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(sub);
    }
}

#[cfg(test)]
mod tests {
    use captain_core::RecordVerdictParams;
    use serde_json::json;

    use super::super::landing::tests::Setup;
    use super::*;

    /// A daemon that died between the verdict and the send-back left the task done, its PR broken
    /// and nobody told (explored with kills, 12/24).
    #[tokio::test]
    async fn a_failed_check_nobody_heard_of_is_found() {
        let w = Setup::new();
        let t = w.work("one", "a.txt", "a\n").await;
        let judged = |result: &str, summary: &str| {
            let v: RecordVerdictParams = serde_json::from_value(json!({
                "taskId": t.id, "runId": null, "verifierRunId": null, "stage": "verifier",
                "result": result, "summary": summary
            }))
            .unwrap();
            w.st.command_as("system", |c, ctx| c.verdict_record(ctx, &v))
                .unwrap();
        };
        let left = || w.st.query(|c| unheard(c, &t.id)).unwrap();
        w.passed(&t);
        assert_eq!(left(), None);
        std::thread::sleep(Duration::from_millis(5));
        w.ship.note(&t.id, format!("{CHECKING}.")).unwrap();
        std::thread::sleep(Duration::from_millis(5));
        judged("fail", "- [fail] the tests are red");
        assert_eq!(left().as_deref(), Some("- [fail] the tests are red"));
        w.ship
            .note(&t.id, format!("It {BROKEN}; sent back"))
            .unwrap();
        assert_eq!(left(), None);
    }
}
