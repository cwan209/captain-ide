//! Captain's turn ended because Claude's servers were overloaded or could not be reached. Workers go
//! on by themselves after that (`runs/service/outage.rs`), but the person's message to Captain lay
//! there until they wrote again (real Claude Code, 12/24). Captain gets it back after the same
//! growing pauses.

use captain_adapters::{AgentEvent, ErrorKind};
use captain_core::Origin;

use super::{Captain, Pending};
use crate::domains::runs::service::outage::{first_pause, pause};

impl Captain {
    pub(super) fn watch_outage(&self, run_id: &str, event: &AgentEvent) {
        match event {
            // A usage limit has a card of its own, and its own rules.
            AgentEvent::Error {
                kind,
                retryable: true,
                ..
            } if *kind != ErrorKind::RateLimit => self.try_again_later(run_id),
            // Only what it gets done says that it is over; other errors do not pass.
            AgentEvent::Error { .. }
            | AgentEvent::ToolCall { .. }
            | AgentEvent::TurnEnded { .. } => {
                self.lock().outages.over(run_id);
            }
            _ => {}
        }
    }

    fn try_again_later(&self, run_id: &str) {
        let Some(me) = self.me.upgrade() else { return };
        let Some((n, ms)) = self.lock().outages.failed(run_id, first_pause(&self.rt)) else {
            return;
        };
        let id = run_id.to_owned();
        tokio::spawn(async move {
            if !pause(&me.rt, ms).await {
                return;
            }
            let _g = me.serial.lock().await;
            {
                let st = me.lock();
                if st.shutting_down || !st.outages.still(&id, n) {
                    return;
                }
            }
            // Written to since, it answers that first; in a terminal of their own they see it.
            if me.held_for_person() || me.live().is_none_or(|r| r.id != id) {
                return;
            }
            let text = match me.cut_off_by_outage(&id) {
                Ok(Some(text)) => text,
                Ok(None) => return,
                Err(e) => {
                    tracing::error!(error = %e, "captain: the history could not be read after an outage");
                    return;
                }
            };
            let p = Pending {
                origin: Origin::System,
                text,
            };
            if let Err(e) = me.deliver(p).await {
                tracing::warn!(error = %e, "captain: could not go on after an outage");
            }
        });
    }
}
