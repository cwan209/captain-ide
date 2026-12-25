//! A subtask that nobody marked for a check of its own is finished by its tests, without a verifier
//! (Luke 12/25: only what matters gets one, and the whole once at the end). A worker's word is not
//! enough: the daemon saw them pass on these very files, or runs them itself. Whatever the tests do
//! not show, or where there are none, a verifier looks at as before.

use std::path::Path;
use std::sync::Arc;

use captain_adapters::no_tests::ran_no_tests;
use captain_core::domains::verdicts::RecordVerdictParams;
use captain_core::{Task, TaskIntent, VerdictResult, VerdictStage};
use captain_protocol::CaptainError;

use super::super::shell::OUTPUT_TAIL;
use super::super::uncommitted::sections;
use super::{Flight, TaskPlace, Verify, VerifyOut, proven};
use crate::domains::git::worktrees::OwnWork;

/// What was handed over, with the person's own checks that passed on it.
pub(super) struct Work<'a> {
    pub task: &'a Task,
    pub place: &'a TaskPlace,
    pub own: Option<&'a OwnWork>,
    pub commands: &'a [String],
    pub since: i64,
}

/// What stands for a verifier's word.
enum Proof {
    /// Its subtasks each had their check, and the whole gets one.
    Subtasks,
    /// The person's own checks, whose verdict is recorded already.
    OwnCommands,
    Tests(String),
}

impl Verify {
    /// Finishes the task on its tests. `None`: a verifier has to check it.
    pub(super) async fn passed_by_tests(
        self: &Arc<Self>,
        work: &Work<'_>,
    ) -> Result<Option<VerifyOut>, CaptainError> {
        let (task, since) = (work.task, work.since);
        if self.needs_verifier(task)? {
            return Ok(None);
        }
        let worded = self.log_head();
        let before = self.worktrees.state_of(work.place).await?;
        let proof = self.proof(work).await?;
        // The task moved on while its tests ran.
        self.drop_withdrawn(&task.id)?;
        if !self.in_commands(&task.id, since) {
            return Ok(Some(VerifyOut::none()));
        }
        let Some(proof) = proof else {
            return Ok(None);
        };
        // Tests that write into the worktree leave something to look at.
        if self.worktrees.state_of(work.place).await? != before {
            return Ok(None);
        }
        let _acting = self.acting.read().await;
        let verdict = match &proof {
            Proof::Tests(line) => Some(self.record(&RecordVerdictParams {
                task_id: task.id.clone(),
                run_id: self.worker_of(&task.id)?.map(|w| w.id),
                verifier_run_id: None,
                stage: VerdictStage::Commands,
                result: VerdictResult::Pass,
                passed: None,
                total: None,
                summary: format!("tests passed: `{line}`"),
            })?),
            Proof::Subtasks | Proof::OwnCommands => None,
        };
        self.worktrees.pin_judged(&task.id, &before).await;
        // Its status is about to change by this check, which must not drop itself for it.
        self.lock().in_flight.remove(&task.id);
        if !self.pass(&task.id, since, worded)? {
            // The criteria changed meanwhile: a verifier reads the new ones.
            let mut st = self.lock();
            st.in_flight
                .entry(task.id.clone())
                .or_insert(Flight::Commands(since));
            return Ok(None);
        }
        self.saved.done(&task.id, 0);
        self.note(
            &task.id,
            match proof {
                Proof::Subtasks => {
                    "Finished without a verifier: its subtasks are done, and the main task is checked as a whole at the end."
                }
                Proof::OwnCommands | Proof::Tests(_) => {
                    "Finished on its tests, without a verifier: the plan does not ask for one here, and the main task is checked as a whole at the end."
                }
            },
        )?;
        Ok(Some(VerifyOut {
            verdict,
            ..VerifyOut::none()
        }))
    }

    /// One that a verifier sent back is for a verifier to look at again.
    fn needs_verifier(&self, task: &Task) -> Result<bool, CaptainError> {
        self.store.query(|c| {
            let last = c.verdict_list(&task.id)?;
            let last = last.iter().find(|v| v.stage == VerdictStage::Verifier);
            Ok(last.is_some_and(|v| v.result != VerdictResult::Pass)
                || c.has_own_check(task, false)?)
        })
    }

    async fn proof(&self, work: &Work<'_>) -> Result<Option<Proof>, CaptainError> {
        let (task, dir) = (work.task, Path::new(work.place.path()));
        let split = self.is_split(&task.id)?;
        let Some(own) = work.own else {
            return Ok(split.then_some(Proof::Subtasks));
        };
        // Only commits reach the result.
        let left = sections(&self.worktrees, &task.id, work.place.path(), &own.base).await;
        if !left.is_empty() {
            return Ok(None);
        }
        if split {
            return Ok(Some(Proof::Subtasks));
        }
        if self.worktrees.same_as(dir, &own.base).await {
            return Ok(None);
        }
        if !work.commands.is_empty() {
            return Ok(Some(Proof::OwnCommands));
        }
        let seen = self.proven.on(dir).await;
        // Running a narrower one again would show nothing about the one that failed.
        if proven::tests_failed(&seen) {
            return Ok(None);
        }
        if let Some(line) = proven::tests_passed(&seen) {
            return Ok(Some(Proof::Tests(line)));
        }
        self.run_again(work, dir).await
    }

    /// Whether subtasks do the work of `id`. With all of them cancelled it did the work itself.
    fn is_split(&self, id: &str) -> Result<bool, CaptainError> {
        self.store.query(|c| {
            let nodes = c.task_nodes()?;
            Ok(nodes.values().any(|n| {
                let t = &n.task;
                t.parent_id.as_deref() == Some(id)
                    && t.archived_at.is_none()
                    && t.intent != TaskIntent::Cancelled
            }))
        })
    }

    /// Runs the tests its worker ran, where a pipe hid how they ended or a file changed since. If
    /// they fail, a verifier finds out why: it may be this run's surroundings.
    async fn run_again(&self, work: &Work<'_>, dir: &Path) -> Result<Option<Proof>, CaptainError> {
        let id = &work.task.id;
        let Some(again) = self
            .proven
            .tests_of(id)
            .filter(|a| proven::belongs(&a.dir, dir))
        else {
            return Ok(None);
        };
        let tests = again.line.clone();
        let began = self.rt.clock.now_ms();
        let live = self
            .checks
            .begin(id, std::slice::from_ref(&tests), &self.rt.clock);
        let ran = self.run_commands(id, &again.dir, &live, work.since).await?;
        let Some(result) = ran.and_then(|r| r.into_iter().next()) else {
            return Ok(None);
        };
        // Of a long output only the end is here, which may be another runner's.
        let whole = result.output.len() < OUTPUT_TAIL;
        if result.ok && whole && ran_no_tests(&tests, &result.output) {
            return Ok(None);
        }
        self.proven.ran(id, dir, again, &result, began).await;
        Ok(result.ok.then_some(Proof::Tests(tests)))
    }
}

#[cfg(test)]
#[path = "by_tests_tests.rs"]
mod tests;
