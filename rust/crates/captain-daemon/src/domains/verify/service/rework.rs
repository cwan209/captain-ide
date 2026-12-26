//! A task whose worker is still changing it is not ready to judge (dogfood #343): the person told
//! the worker something while its task was being verified, the worker committed, and the verdict
//! was voided with a card telling the person to undo what "the verifier" did. Such a check is
//! dropped and the task goes back to its worker, who hands it over again when it is done. Words
//! alone drop nothing.

use std::time::{Duration, Instant};

use captain_adapters::Origin;
use captain_core::domains::runs::RunListParams;
use captain_core::{Event, ReadEventsParams, Run, RunRole, RunState, TaskIntent, TaskTreeParams};
use captain_protocol::CaptainError;

use super::{Panel, TaskPlace, Verify};
use crate::run_control::short_id;

impl Verify {
    /// The person spoke to `task_id`'s worker (typed in its terminal, or sent it a message). That
    /// ends no check: most such words are questions (Luke 12/24: "done?" set his task back to todo).
    /// The worker takes the task back when they ask for more (`runs/service/signals.rs`), and a
    /// change it makes without doing so is seen when the verdict comes.
    pub fn person_spoke_to_worker(&self, task_id: &str) {
        let spoke = Spoke {
            at: Instant::now(),
            seq: self.log_head(),
        };
        self.lock().spoke.insert(task_id.to_owned(), spoke);
    }

    /// Whether the person's words are so fresh that `worker` may not have begun to answer them.
    pub(super) fn unheard(&self, task_id: &str, worker: &str) -> bool {
        let spoke = self.lock().spoke.get(task_id).copied();
        spoke.is_some_and(|s| s.at.elapsed() < HEARD && !self.turned_since(worker, s.seq))
    }

    /// Its worker is still in a turn it began during the check: what it does there is not checked.
    pub(super) async fn never_ended(&self, task_id: &str) -> Result<(), CaptainError> {
        self.back_to_worker(
            task_id,
            "You are still at work on this task after you handed it over, so its check does not count.",
        )
        .await
    }

    /// The worktree changed during the check while its worker was still at work, or after the
    /// person spoke to the worker around the time it handed over: that is the worker's change,
    /// not the verifier's, so nothing is undone and nobody is asked. Dogfood r4 (#392): the person
    /// typed a line just as the worker ran `capi task set --intent verify`; the line was noted
    /// while the task was still todo, the worker acted on it during the check, and the verdict
    /// was voided with a card to the person.
    ///
    /// Also when the worker had a turn during the check (#670): someone gave it more work (a new
    /// brief, a message from its leader), it committed while the verifier ran, then went idle again
    /// before the verdict came.
    pub(super) async fn worker_still_working(
        &self,
        task_id: &str,
        flight: &Panel,
    ) -> Result<bool, CaptainError> {
        let spoke = self.lock().spoke.get(task_id).copied();
        let worker = self.worker_of(task_id)?;
        let busy = worker.as_ref().is_some_and(|w| {
            matches!(w.state, RunState::Working | RunState::WaitingPermission)
                || self.turned_since(&w.id, flight.seq)
        }) || spoke.is_some_and(|s| spoke_near(s.at, flight.started));
        if busy {
            self.back_to_worker(
                task_id,
                "Your worktree changed while this task was being verified, so the check was dropped.",
            )
            .await?;
        }
        Ok(busy)
    }

    /// The event log's head, kept when a check starts.
    pub(super) fn log_head(&self) -> i64 {
        self.store
            .query(captain_core::Core::last_seq)
            .unwrap_or(i64::MAX)
    }

    /// Whether `run` started a turn after event `seq` (the end of the turn that handed the task
    /// over is no new turn).
    pub(super) fn turned_since(&self, run: &str, seq: i64) -> bool {
        let p = ReadEventsParams {
            since: seq,
            limit: Some(1000),
            entity: Some("run".into()),
            entity_id: Some(run.to_owned()),
            ..ReadEventsParams::default()
        };
        self.store.query(|c| c.read_events(&p)).is_ok_and(|evs| {
            evs.iter().any(|e| {
                e.payload
                    .get("after")
                    .and_then(|a| a.get("state"))
                    .and_then(|s| s.as_str())
                    == Some("working")
            })
        })
    }

    /// Whether an agent of another task of the tree worked since event `seq` in the plain folder that
    /// they share. It wrote its own files there, and each check of a neighbour ended with a card that
    /// said "void" (exploratory test, 12/26). Other verifiers don't count: they must change nothing.
    pub(super) fn others_wrote(
        &self,
        task_id: &str,
        place: &TaskPlace,
        seq: i64,
    ) -> Result<bool, CaptainError> {
        let TaskPlace::Plain { root_id, .. } = place else {
            return Ok(false);
        };
        let p = TaskTreeParams {
            root_id: Some(root_id.clone()),
            ..TaskTreeParams::default()
        };
        let runs = self.store.query(|c| {
            let mut runs = Vec::new();
            for n in c.task_tree(&p)?.nodes {
                if n.task.id != task_id {
                    let p = RunListParams {
                        task_id: Some(n.task.id),
                        limit: Some(50),
                        ..RunListParams::default()
                    };
                    runs.extend(c.run_list(&p)?.items);
                }
            }
            Ok(runs)
        })?;
        Ok(runs
            .iter()
            .any(|r| r.role != RunRole::Verifier && self.worked_since(r, seq)))
    }

    /// Whether `run` is in a turn, or was in one at any time since event `seq`.
    fn worked_since(&self, run: &Run, seq: i64) -> bool {
        let p = ReadEventsParams {
            since: seq,
            limit: Some(1000),
            entity: Some("run".into()),
            entity_id: Some(run.id.clone()),
            ..ReadEventsParams::default()
        };
        let in_turn = |e: &Event, side: &str| {
            let state = e.payload.get(side).and_then(|s| s.get("state"));
            matches!(
                state.and_then(|s| s.as_str()),
                Some("working" | "waiting_permission")
            )
        };
        matches!(run.state, RunState::Working | RunState::WaitingPermission)
            || self.store.query(|c| c.read_events(&p)).is_ok_and(|evs| {
                evs.iter()
                    .any(|e| in_turn(e, "before") || in_turn(e, "after"))
            })
    }

    async fn back_to_worker(&self, task_id: &str, why: &str) -> Result<(), CaptainError> {
        self.move_to(task_id, |_, t| {
            Ok(match t.intent {
                TaskIntent::Verify => TaskIntent::Todo,
                other => other,
            })
        })?;
        tracing::info!(
            task = task_id,
            "check dropped: the worker is still changing the task"
        );
        if let Some(w) = self.worker_of(task_id)?.filter(|w| w.state.is_live()) {
            let id = short_id(task_id);
            let text = format!(
                "[capi] {why} When you are done, hand it over again: `capi task set {id} --intent verify --expect-version <version from capi task get>`."
            );
            if let Err(err) = self
                .rt
                .run_control()
                .send_to_run(&w.id, &text, Origin::System)
                .await
            {
                tracing::warn!(run = w.id, error = %err, "could not tell the worker");
            }
        }
        Ok(())
    }
}

/// Words the person said to the worker this close before the check began may still be in the
/// worker's turn when it hands over.
const HANDOVER_GRACE: Duration = Duration::from_secs(120);

/// Claude starts a turn well within this after Enter.
const HEARD: Duration = Duration::from_secs(5);

/// When the person last spoke to a worker.
#[derive(Debug, Clone, Copy)]
pub(super) struct Spoke {
    at: Instant,
    /// The event log's head then.
    seq: i64,
}

fn spoke_near(spoke: Instant, started: Instant) -> bool {
    spoke + HANDOVER_GRACE >= started
}

#[cfg(test)]
#[path = "rework_tests.rs"]
mod tests;
