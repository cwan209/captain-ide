//! "Go on" on the card about an agent that ended in the middle of its work: it goes on in its own
//! conversation. Starting the task again gave it to a new agent, which knew nothing of the half-done
//! work and paid for reading everything again (exploratory test 12/23: the system had killed six
//! agents). The answer is the daemon's to act on, so what the agent is told does not go on the task
//! as a request of the person.

use captain_adapters::Origin;
use captain_core::{Ask, TaskIntent};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::next_step::{last_planner, last_worker};
use super::stalled::Why;
use super::watchdog::{Watchdog, is_ours};
use crate::domains::asks::with_fix;
use crate::events::Committed;

/// The answer the card offers. The desktop card shows it in the person's language and sends these
/// words.
pub(super) const GO_ON: &str = "Go on";

/// What the agent reads.
const NOTE: &str = "Your process ended in the middle of this task: nobody stopped you on purpose. The last tool call may not have completed. See what is already done in this directory (`git status`, `git log`), then finish the task as its brief says.";

const PLAN_NOTE: &str = "Your process ended while you were writing this plan: nobody stopped you on purpose. The last tool call may not have completed. Finish the plan and submit it.";

/// The desktop card finds the reason by these words.
const COULD_NOT: &str = " It could not go on: ";

/// The cards of a batch that were answered.
pub(super) fn answered(batch: &Committed) -> Vec<String> {
    let is = |json: &Value| json.get("type").and_then(Value::as_str) == Some("ask.answered");
    batch
        .0
        .iter()
        .filter(|e| is(&e.json))
        .map(|e| e.entity_id.clone())
        .collect()
}

pub(in crate::domains) fn says_go_on(ask: &Ask) -> bool {
    is_ours(ask) && ask.answer.as_deref().map(str::trim) == Some(GO_ON)
}

impl Watchdog {
    pub(super) async fn go_on(&self, ask: &str) -> Result<(), CaptainError> {
        let ask = self.store.query(|c| c.ask_get(ask))?.ask;
        if !says_go_on(&ask) {
            return Ok(());
        }
        let Some(task) = &ask.task_id else {
            return Ok(());
        };
        if self.lift(task)? {
            return Ok(());
        }
        let (planner, worker) = self
            .store
            .query(|c| Ok((last_planner(c, task)?, last_worker(c, task)?)))?;
        let note = if planner.is_some() { PLAN_NOTE } else { NOTE };
        let Some(run) = planner.or(worker) else {
            return Ok(());
        };
        // Someone was quicker, with a message or a new agent.
        if run.state.is_live() {
            return Ok(());
        }
        let rc = self.rt.run_control();
        let sent = rc
            .write_to_agent(&run.id, note, "", Origin::System)
            .await
            .map(drop);
        match &sent {
            Ok(()) => self.lock().not_resumed.remove(&run.id),
            Err(e) => self.lock().not_resumed.insert(run.id, with_fix(e)),
        };
        sent
    }

    /// Takes back "blocked" from a task nobody is at work on: its agent is not started again while
    /// it is set so. Whether that is all there is to do, as no agent of its own goes on with it.
    fn lift(&self, task: &str) -> Result<bool, CaptainError> {
        let (blocked, own) = self.store.query(|c| {
            let t = c.task_get(task)?.task;
            let own = last_worker(c, task)?.filter(|_| t.child_count == 0);
            Ok((t.task.intent == TaskIntent::Blocked, own))
        })?;
        if !blocked || own.as_ref().is_some_and(|r| r.state.is_live()) {
            return Ok(false);
        }
        let lifted = self.store.move_task(task, |_, t| {
            Ok(match t.intent {
                TaskIntent::Blocked => TaskIntent::Todo,
                other => other,
            })
        })?;
        Ok(lifted && own.is_none())
    }

    /// For the card that comes after such an answer: the same words again, with nothing about the
    /// answer, read as a button that does nothing (exploratory test 12/23).
    pub(super) fn not_resumed(&self, why: &Why) -> String {
        let (Why::Ended(run) | Why::NotPlanned(run)) = why else {
            return String::new();
        };
        let st = self.lock();
        st.not_resumed
            .get(run)
            .map_or_else(String::new, |e| format!("{COULD_NOT}{e}"))
    }
}
