//! "Go on" on the card about an agent that ended in the middle of its work: it goes on in its own
//! conversation. Starting the task again gave it to a new agent, which knew nothing of the half-done
//! work and paid for reading everything again (exploratory test 12/23: the system had killed six
//! agents). The answer is the daemon's to act on, so what the agent is told does not go on the task
//! as a request of the person.

use captain_adapters::Origin;
use captain_core::Ask;
use captain_protocol::CaptainError;
use serde_json::Value;

use super::stalled::last_worker;
use super::watchdog::{Watchdog, is_ours};
use crate::events::Committed;

/// The answer the card offers. The desktop card shows it in the person's language and sends these
/// words.
pub(super) const GO_ON: &str = "Go on";

/// What the agent reads.
const NOTE: &str = "Your process ended in the middle of this task: nobody stopped you on purpose. The last tool call may not have completed. See what is already done in this directory (`git status`, `git log`), then finish the task as its brief says.";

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

fn says_go_on(ask: &Ask) -> bool {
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
        let Some(run) = self.store.query(|c| last_worker(c, task))? else {
            return Ok(());
        };
        // Someone was quicker, with a message or a new agent.
        if run.state.is_live() {
            return Ok(());
        }
        let rc = self.rt.run_control();
        rc.write_to_agent(&run.id, NOTE, "", Origin::System)
            .await
            .map(drop)
    }
}
