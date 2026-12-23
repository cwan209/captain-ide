//! The task list digest (`captain::digest`) for the person's next message, once per change.

use captain_core::{AskListParams, AskState};
use sha2::{Digest as _, Sha256};

use super::Captain;
use crate::domains::captain::{checkpoint::hex_prefix, digest::task_digest};

/// `<session>|<hash>` of the digest Captain's session was given last. Kept across restarts: the
/// same list again put a multi-line note under the person's first message after each one, and
/// Claude Code takes a typed input of four lines or more as a paste (Mac mini 12/21).
const SEEN_FILE: &str = "captain-digest.txt";

impl Captain {
    /// `(hash, note)` when this Captain session has not seen the task list as it is now.
    pub(super) fn digest_update(&self, session: Option<&str>) -> Option<(String, String)> {
        let now = self.rt.clock.now_ms();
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
                Ok(task_digest(&c.task_nodes()?, asks, now))
            })
            .ok()?;
        let hash = hex_prefix(&Sha256::digest(note.as_bytes()), 8);
        let key = format!("{}|{hash}", session.unwrap_or(""));
        let seen = {
            let mut st = self.lock();
            // A restart forgets what the resumed session was given; the file remembers.
            if st.digest_seen.is_empty() {
                st.digest_seen = std::fs::read_to_string(self.opts.home.join(SEEN_FILE))
                    .map(|s| s.trim().to_owned())
                    .unwrap_or_default();
            }
            st.digest_seen == key
        };
        (!seen).then_some((hash, note))
    }

    /// Recorded under the session that got it: one started by this message has its own id now.
    pub(super) fn digest_given(&self, given: Option<&(String, String)>, session: Option<&str>) {
        if let Some((hash, _)) = given {
            let key = format!("{}|{hash}", session.unwrap_or(""));
            if std::fs::write(self.opts.home.join(SEEN_FILE), format!("{key}\n")).is_err() {
                // Not fatal: the session is just handed the same list again after a restart.
                tracing::warn!("captain digest state not written");
            }
            self.lock().digest_seen = key;
        }
    }
}
