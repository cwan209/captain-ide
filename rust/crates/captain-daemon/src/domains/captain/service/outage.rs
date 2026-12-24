//! Captain's turn ended because Claude's servers could not be reached, or at the usage limit. Once
//! that is over workers are told to go on, but the person's message to Captain lay there until they
//! wrote again (real Claude Code, 12/24). When to try is for the runs domain (`outage`, `limit`).

use captain_core::Origin;

use super::{Captain, Pending, unanswered};
use crate::run_control::StoppedBy;

impl Captain {
    /// Gives Captain's run `run_id` what it has not answered. False when it needs nothing.
    pub(super) async fn give_back(&self, run_id: &str, by: StoppedBy) -> bool {
        let _g = self.serial.lock().await;
        // In a terminal the person opened they see it themselves.
        if self.lock().shutting_down
            || self.held_for_person()
            || self.live().is_none_or(|r| r.id != run_id)
        {
            return false;
        }
        let why = match by {
            StoppedBy::Outage => unanswered::OUTAGE,
            StoppedBy::Limit => unanswered::LIMIT,
        };
        let text = match self.cut_off_by(why, run_id) {
            Ok(Some(text)) => text,
            Ok(None) => return false,
            Err(e) => {
                tracing::error!(error = %e, "captain: the history could not be read to go on");
                return false;
            }
        };
        let p = Pending {
            origin: Origin::System,
            text,
        };
        match self.deliver(p).await {
            Ok(_) => true,
            Err(e) => {
                tracing::warn!(error = %e, "captain: could not go on");
                false
            }
        }
    }
}
