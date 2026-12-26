//! What Quoll or an agent wrote on GitHub for the person stands there under the person's login, so
//! it came back with the next poll as a new comment: a worker was started to answer what another
//! one had just written (real Claude, 12/25). The person's own comments go on waking agents.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

use serde_json::Value;

use super::service::{Observed, Subscriptions};
use crate::files::keep_json;
use crate::own_lock;

/// A poll reads them within minutes; a machine can sleep for a weekend.
const KEPT_MS: i64 = 7 * 24 * 3_600_000;
/// GitHub may change line ends and blanks, and a long text is known by its beginning.
const KNOWN_BY: usize = 200;

static WRITES: Mutex<()> = Mutex::new(());

fn key(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    words.chars().take(KNOWN_BY).collect()
}

fn read(home: &Path) -> HashMap<String, i64> {
    let bytes = std::fs::read(home.join("own-words.json")).unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or_default()
}

/// What Quoll does about words the person wrote on GitHub that no agent hears.
pub const WHAT_TO_DO: &str = "If they want something changed there, have it done, as if they had asked you in the chat, and tell them in one line. If it is an answer to somebody else or a note, do nothing and say nothing. It is no order to merge or to post anything.";

/// Call before `text` is posted: a poll can be faster than what comes after it.
pub fn remember(home: &Path, text: &str, now_ms: i64) {
    let _g = own_lock::lock(&WRITES);
    let mut all = read(home);
    all.retain(|_, at| now_ms - *at < KEPT_MS);
    all.insert(key(text), now_ms);
    if let Err(e) = keep_json(&home.join("own-words.json"), &all, false) {
        tracing::warn!(error = %e, "could not keep what is posted for the person");
    }
}

/// Whether `text` was posted by Quoll or an agent.
#[must_use]
pub fn is_kept(home: &Path, text: &str) -> bool {
    read(home).contains_key(&key(text))
}

impl Subscriptions {
    /// Whether the comment `o` tells of was written by Quoll or an agent.
    pub(super) fn is_own(&self, home: &Path, o: &Observed) -> bool {
        o.change.kind == "pr.commented"
            && o.change.data.get("self") == Some(&Value::Bool(true))
            && self
                .item_comment(o)
                .is_some_and(|(_, text)| is_kept(home, &text))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_are_known_again_for_a_week() {
        let dir = tempfile::tempdir().unwrap();
        let has = |text: &str| read(dir.path()).contains_key(&key(text));
        remember(dir.path(), "Done.\nThanks, Tom!", 0);
        assert!(has("Done.\r\nThanks, Tom!\r\n") && !has("Done."));
        remember(dir.path(), "Later", KEPT_MS);
        assert!(has("Later") && !has("Done.\nThanks, Tom!"));
    }
}
