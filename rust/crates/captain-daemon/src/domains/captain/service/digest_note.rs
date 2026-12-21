//! The task list digest (`captain::digest`) for the person's next message, once per change.

use captain_core::{AskListParams, AskState};
use sha2::{Digest as _, Sha256};

use super::Captain;
use crate::domains::captain::{checkpoint::hex_prefix, digest::task_digest};

impl Captain {
    /// `(hash, note)` when this Captain session has not seen the task list as it is now.
    pub(super) fn digest_update(&self, session: Option<&str>) -> Option<(String, String)> {
        let note = self
            .store
            .query(|c| {
                let asks = c
                    .ask_list(&AskListParams {
                        state: Some(AskState::Open),
                        route_to: Some("user".into()),
                        limit: Some(500),
                        ..AskListParams::default()
                    })?
                    .items
                    .len();
                Ok(task_digest(&c.task_nodes()?, asks))
            })
            .ok()?;
        let hash = hex_prefix(&Sha256::digest(note.as_bytes()), 8);
        let seen = self.lock().digest_seen == format!("{}|{hash}", session.unwrap_or(""));
        (!seen).then_some((hash, note))
    }

    /// Recorded under the session that got it: one started by this message has its own id now.
    pub(super) fn digest_given(&self, given: Option<&(String, String)>, session: Option<&str>) {
        if let Some((hash, _)) = given {
            self.lock().digest_seen = format!("{}|{hash}", session.unwrap_or(""));
        }
    }
}
