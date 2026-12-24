//! Hooks of an agent whose start is not on its row yet. The process runs before the row says so,
//! and on a busy machine its first hooks came in between. They were taken for a run still in the
//! queue, which they cannot move, and none came after them for an agent that only waits: it showed
//! "starting" for good, and what the person wrote to it was never typed (12/23, after a restart).

use captain_adapters::AgentEvent;
use captain_core::{Confidence, RunState};

use super::{Runs, lock};
use crate::domains::runs::reduce::state_at_start;

impl Runs {
    /// Keep what `event` says about a run still `queued`, for when its start is recorded.
    pub(super) fn keep_early(&self, id: &str, event: &AgentEvent, idle_at_start: bool) {
        let Some(state) = state_at_start(event, idle_at_start) else {
            return;
        };
        lock(&self.st).early_states.insert(id.to_owned(), state);
        // The start may have been recorded since the row was read.
        self.apply_early(id);
    }

    /// Whoever takes the entry applies it, so it happens once.
    pub(super) fn apply_early(&self, id: &str) {
        let Ok(run) = self.get(id) else { return };
        if run.state != RunState::Starting {
            return;
        }
        let Some(to) = lock(&self.st).early_states.remove(id) else {
            return;
        };
        let moved = self.transition(id, to, Confidence::Certain, "before_start_recorded", None);
        if moved.is_some() {
            self.agent_works(&run);
        }
        self.spawn_flush(id);
    }
}
