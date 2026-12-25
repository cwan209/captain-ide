//! When a variant's turn is really over. Claude runs a team's own `Stop` hooks beside Captain's, and
//! one that has the tests run sends the agent on while they are red. Captain's answers first, so the
//! variant was stopped under the team's and judged without the fix (exploratory HS110, 12/24). A
//! headless session says `result`, with its bill, only after all of them.

use std::sync::Arc;
use std::time::Duration;

use captain_adapters::pick::runs_headless;
use captain_adapters::{AgentEvent, UsageSource};
use captain_core::{Run, RunState};

use crate::domains::trials::{Phase, Trials};

/// Claude Code ends such a hook itself after 10 min: without a word by then, none will come.
const LIMIT: Duration = Duration::from_secs(11 * 60);

/// The turn a variant's worker is in.
#[derive(Debug, Clone, Default)]
pub(crate) struct Turn {
    /// Its bill came, or the agent went on since the last one. `None`: nothing heard yet.
    billed: Option<bool>,
    /// The agent stopped, and the bill has not come.
    waiting: bool,
    /// How often it came to wait so: a timer belongs to one of them.
    waits: u32,
}

impl Turn {
    /// Takes in what the agent did; true when that ended the wait for the bill.
    pub(crate) fn heard(&mut self, event: &AgentEvent) -> bool {
        let billed = match event {
            AgentEvent::Usage {
                source: UsageSource::Stream,
                cost_usd: Some(_),
                ..
            } => true,
            AgentEvent::ToolCall { .. } | AgentEvent::UserInput { .. } => false,
            _ => return false,
        };
        self.billed = Some(billed);
        std::mem::take(&mut self.waiting) && billed
    }

    /// Whether a bill is on `run` already: a fast agent can send it before it is followed here.
    fn over(&self, run: &Run) -> bool {
        self.billed
            .unwrap_or(run.cost_usd.is_some() && !run.cost_is_estimate)
    }
}

impl Trials {
    /// Whether the idle worker of a variant may still be sent on by a hook of its turn. The bill ends
    /// the wait (`on_agent_event`), and so does [`LIMIT`].
    pub(super) fn in_stop_hooks(self: &Arc<Self>, run: &Run) -> bool {
        if run.state != RunState::Idle || !runs_headless(&run.model) {
            return false;
        }
        let wait = {
            let mut st = self.lock();
            let Some(key) = st.by_run.get(&run.id).cloned() else {
                return false;
            };
            let Some(live) = st.variants.get_mut(&key) else {
                return false;
            };
            if live.turn.over(run) {
                return false;
            }
            if live.turn.waiting {
                return true;
            }
            live.turn.waiting = true;
            live.turn.waits += 1;
            live.turn.waits
        };
        let me = Arc::downgrade(self);
        let run_id = run.id.clone();
        tokio::spawn(async move {
            tokio::time::sleep(LIMIT).await;
            if let Some(me) = me.upgrade()
                && me.still_waits(&run_id, wait)
            {
                tracing::warn!(run_id, "a variant's turn never ended with a bill");
                me.work_ended(&run_id);
            }
        });
        true
    }

    fn still_waits(&self, run_id: &str, wait: u32) -> bool {
        let st = self.lock();
        st.by_run
            .get(run_id)
            .and_then(|key| st.variants.get(key))
            .is_some_and(|l| {
                l.turn.waiting
                    && l.turn.waits == wait
                    && matches!(&l.phase, Phase::Working { run } if run == run_id)
            })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bill() -> AgentEvent {
        AgentEvent::Usage {
            source: UsageSource::Stream,
            estimate: false,
            cost_usd: Some(0.1),
            tokens_in: None,
            tokens_out: None,
            ctx_tokens: None,
            ctx_window: None,
            ctx_pct: None,
        }
    }

    #[test]
    fn only_the_bill_ends_the_wait_and_work_starts_a_new_turn() {
        let mut turn = Turn {
            waiting: true,
            ..Turn::default()
        };
        let context = AgentEvent::Usage {
            source: UsageSource::Stream,
            estimate: false,
            cost_usd: None,
            tokens_in: None,
            tokens_out: None,
            ctx_tokens: Some(1),
            ctx_window: None,
            ctx_pct: None,
        };
        assert!(!turn.heard(&context), "context use is no bill");
        assert!(turn.waiting);
        assert!(turn.heard(&bill()));
        assert_eq!(turn.billed, Some(true));
        let asked_on = AgentEvent::UserInput {
            text: "go on".into(),
            msg_id: None,
            mid_turn: false,
            origin: None,
        };
        assert!(!turn.heard(&asked_on));
        assert_eq!(turn.billed, Some(false), "the next turn has its own bill");
        assert!(!turn.heard(&bill()), "nothing waited for it");
    }
}
