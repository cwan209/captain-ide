//! What the source knew of a PR before a poll: the line between news and history (§14.3).

use std::collections::HashSet;

use serde_json::Value;

use super::github_pr::{PrComment, str_or};
use crate::clock::ms_from_iso;

/// GitHub's clock and this machine's differ a little; a comment that close to the last poll is news.
const CLOCK_MARGIN_MS: i64 = 120_000;

/// What is known of an item before this poll.
#[derive(Debug, Clone, Default)]
pub struct Before {
    /// It was in the previous snapshot.
    pub seen: bool,
    /// The comments and reviews that snapshot held.
    pub comments: HashSet<(String, String)>,
    /// When the source last polled, in ms.
    pub polled_at: Option<i64>,
}

impl Before {
    #[must_use]
    pub fn new(snapshot: Option<&Value>, polled_at: Option<i64>) -> Self {
        let comments = snapshot
            .and_then(|s| s.get("comments")?.as_array())
            .into_iter()
            .flatten()
            .map(|c| (str_or(c, "kind", ""), str_or(c, "id", "")))
            .collect();
        Self {
            seen: snapshot.is_some(),
            comments,
            polled_at,
        }
    }

    /// A PR followed only from now on may be old: what people wrote on it before the last poll is
    /// history. Its present state (CI, conflicts) is not.
    pub(super) fn is_history(&self, c: &PrComment) -> bool {
        !self.seen
            && c.at
                .as_deref()
                .and_then(ms_from_iso)
                .zip(self.polled_at)
                .is_some_and(|(at, polled)| at < polled - CLOCK_MARGIN_MS)
    }
}
