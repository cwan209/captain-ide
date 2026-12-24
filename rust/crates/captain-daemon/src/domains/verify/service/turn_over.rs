//! A worker that handed its task over is not finished while Claude still runs the hooks at the end
//! of its turn. A team that has its tests run there (a `Stop` hook that refuses while they are red)
//! had the work landed under the running tests, red or not (exploratory I97, 12/23). So a check is
//! acted on only once that turn is really over: refused, the worker goes on and commits, and the
//! verdict is not about its work any more.

use std::time::{Duration, Instant};

use captain_core::{AgentStatus, Run, RunState};
use captain_protocol::CaptainError;

use super::{Flight, Verify};

/// Claude Code ends such a hook itself after 10 min; an agent that goes on longer is doing
/// something else.
const LIMIT: Duration = Duration::from_secs(11 * 60);
const LOOK: Duration = Duration::from_millis(250);

/// Idle for the `Stop` hook, yet at work by the agent's own word: other hooks of that turn run.
/// Work it left in the background says the same, and may never end.
fn in_hooks(run: &Run, background: bool) -> bool {
    run.state == RunState::Idle && run.agent_status == Some(AgentStatus::Working) && !background
}

impl Verify {
    /// Waits, before the check `panel` of the task is acted on, until its worker's turn is over:
    /// also the one in which it answers the person. False: it goes on and on.
    pub(super) async fn turn_over(&self, task_id: &str, panel: u64) -> Result<bool, CaptainError> {
        let start = Instant::now();
        let mut at_work = false;
        while !self.stopping() && start.elapsed() < LIMIT {
            let seq = match self.lock().in_flight.get(task_id) {
                Some(Flight::Panel(p)) if p.id == panel && !p.starting && p.answered() => p.seq,
                _ => return Ok(true),
            };
            let Some(worker) = self.worker_of(task_id)? else {
                return Ok(true);
            };
            let background = self.rt.run_control().has_background_work(&worker.id);
            // Working before its first `Stop` is the turn it handed over in: `last_words` waits.
            let sent_on = matches!(
                worker.state,
                RunState::Working | RunState::WaitingPermission
            ) && self.turned_since(&worker.id, seq);
            let unheard = worker.state.is_live() && self.unheard(task_id, &worker.id);
            if !in_hooks(&worker, background) && !sent_on && !unheard {
                return Ok(true);
            }
            at_work = sent_on;
            tokio::time::sleep(LOOK).await;
        }
        Ok(!at_work)
    }
}
