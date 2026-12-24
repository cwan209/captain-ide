//! Orders on a PR that were sent to GitHub and not noted as done: the daemon was killed in between.
//! Given again after the restart, a comment stood on the PR twice, and a merge that went through was
//! refused as "already merged" (exploratory C31, 12/24). So GitHub is asked first.

use std::path::Path;

use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;

use super::pr::{FRESH_MS, gh, squeezed};
use crate::clock::ms_from_iso;
use crate::domains::captain::pr_words::Action;
use crate::domains::verify::in_flight::InFlightFile;

/// How far GitHub's clock may be behind this computer's.
const SKEW_MS: i64 = 2 * 60 * 1000;

/// When each such order was sent.
#[derive(Debug)]
pub(super) struct Begun(InFlightFile<i64>);

impl Begun {
    pub(super) fn new(home: &Path) -> Self {
        let file = InFlightFile::named(home, "pr-orders.json");
        file.load();
        Self(file)
    }

    pub(super) fn at(&self, order: &str) -> Option<i64> {
        self.0.get(order)
    }

    /// The first time counts: what it did may be from then. Orders nobody can give any more go.
    pub(super) fn begin(&self, order: &str, now_ms: i64) {
        self.0.update(|m| {
            m.retain(|_, at| now_ms - *at <= FRESH_MS);
            m.entry(order.to_owned()).or_insert(now_ms);
        });
    }

    pub(super) fn over(&self, order: &str) {
        self.0.forget(order);
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Written {
    body: String,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    viewer_did_author: bool,
}

#[derive(Debug, Deserialize)]
struct Comments {
    comments: Vec<Written>,
}

/// Whether the order sent at `at` did what it says. Approving and labelling again changes nothing.
pub(super) async fn went_through(
    action: Action,
    url: &str,
    state: &str,
    text: &str,
    at: i64,
) -> Result<bool, CaptainError> {
    Ok(match action {
        Action::Merge => state == "MERGED",
        Action::Close => state == "CLOSED",
        Action::Approve | Action::Label => false,
        Action::Comment => {
            let out = gh(&["pr", "view", url, "--json", "comments"]).await?;
            let seen: Comments = serde_json::from_str(&out.stdout).map_err(|_| {
                CaptainError::new(ErrorCode::Internal, "GitHub's answer could not be read")
            })?;
            is_among(&seen.comments, text, at)
        }
    })
}

fn is_among(comments: &[Written], text: &str, at: i64) -> bool {
    comments.iter().any(|c| {
        let written = c.created_at.as_deref().and_then(ms_from_iso);
        c.viewer_did_author
            && written.is_some_and(|t| t >= at - SKEW_MS)
            && squeezed(&c.body) == squeezed(text)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const AT: i64 = 1_800_000_000_000;

    fn written(body: &str, after_ms: i64, mine: bool) -> Written {
        Written {
            body: body.into(),
            created_at: Some(crate::clock::iso_from_ms(AT + after_ms)),
            viewer_did_author: mine,
        }
    }

    #[test]
    fn only_their_own_comment_from_then_on_counts() {
        let is = |c: Written| is_among(&[c], "please\nrebase", AT);
        assert!(is(written("please rebase", 500, true)));
        assert!(!is(written("please rebase", 500, false)));
        assert!(!is(written("please rebase", -3_600_000, true)));
        assert!(!is(written("please test", 500, true)));
    }

    #[test]
    fn an_order_outlives_the_daemon_until_it_is_over() {
        let dir = tempfile::tempdir().unwrap();
        let first = Begun::new(dir.path());
        first.begin("a", AT);
        first.begin("a", AT + 1000);
        assert_eq!(Begun::new(dir.path()).at("a"), Some(AT));
        // Too old to be given again.
        first.begin("b", AT + FRESH_MS + 1);
        assert_eq!(Begun::new(dir.path()).at("a"), None);
        first.over("b");
        assert_eq!(Begun::new(dir.path()).at("b"), None);
    }
}
