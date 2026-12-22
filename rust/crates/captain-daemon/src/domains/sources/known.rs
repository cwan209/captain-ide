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
    /// The facts already reported, oldest first.
    pub reported: Vec<String>,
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
            reported: Vec::new(),
        }
    }

    /// The key of a CI result. The same result as the last one reported has its key, so a failing
    /// re-run is no news; one that was reported before that (failed, passed, failed again; or a
    /// force-push back) gets a key of its own.
    pub(super) fn ci_key(&self, result: &str, sha: &str) -> String {
        let key = format!("{result}@{sha}");
        let fact = |k: &str| k.split('#').next().unwrap_or(k).to_owned();
        let last = self
            .reported
            .iter()
            .rfind(|k| k.starts_with("ci_failed@") || k.starts_with("ci_passed@"));
        if let Some(last) = last.filter(|k| fact(k) == key) {
            return last.clone();
        }
        match self.reported.iter().filter(|k| fact(k) == key).count() {
            0 => key,
            n => format!("{key}#{}", n + 1),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ci_result_is_new_when_it_differs_from_the_last_one() {
        let mut b = Before::default();
        let mut poll = |result: &str, sha: &str| {
            let key = b.ci_key(result, sha);
            let new = !b.reported.contains(&key);
            if new {
                b.reported.push(key);
                b.reported.push("comment@1".into());
            }
            new
        };
        assert!(poll("ci_failed", "a"));
        assert!(!poll("ci_failed", "a"));
        assert!(poll("ci_passed", "a"));
        assert!(poll("ci_failed", "a"));
        assert!(!poll("ci_failed", "a"));
        assert!(poll("ci_passed", "a"));
        assert!(poll("ci_failed", "a"));
        assert!(poll("ci_failed", "b"));
        // A force-push back.
        assert!(poll("ci_failed", "a"));
        assert!(!poll("ci_failed", "a"));
    }
}
