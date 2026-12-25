//! A PR to be merged when it is done (`pr_when_done.rs`) that GitHub would not take yet: checks that
//! still ran, a conflict that Quoll solves by itself. Nothing else says when that is over, and the
//! person was promised that nobody asks them. So the chat agent hears it then.

use std::collections::HashMap;
use std::path::Path;

use captain_core::Core;
use captain_protocol::CaptainError;
use serde::{Deserialize, Serialize};

use super::Captain;
use super::pr::{PrOrder, conflict};
use super::pr_promised::Kept;
use super::pr_when_done::{at_check, standing};
use crate::clock::ms_from_iso;
use crate::domains::sources::pr_checks::{has_checks, last_look};
use crate::domains::sources::pr_status::PrStatus;
use crate::domains::subscriptions::pr_links::prs_in;
use crate::domains::verify::in_flight::InFlightFile;

/// GitHub's list and its page of one PR can say different things for good: not a turn for each look.
const TRIES: u8 = 5;
/// What the chat agent reads after the reason why it cannot merge yet.
pub(super) const HOLDS: &str = "The person's words hold: no card. You hear when nothing is in the way any more; run this again then";
const FORGET_MS: i64 = 24 * 3_600_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Later {
    /// When it was refused last: a look from before that is old.
    since_ms: i64,
    tries: u8,
    /// The agent was told that it can go on, and has not tried again.
    told: bool,
}

/// Those that wait, by the address of the PR.
#[derive(Debug)]
pub(super) struct Refused(InFlightFile<Later>);

impl Refused {
    pub(super) fn new(home: &Path) -> Self {
        let file = InFlightFile::named(home, "captain-merge-later.json");
        file.load();
        Self(file)
    }

    fn add(&self, url: &str, now_ms: i64) {
        self.0.update(|m| {
            let tries = m.get(url).map_or(0, |l| l.tries).saturating_add(1);
            let later = Later {
                since_ms: now_ms,
                tries,
                told: tries > TRIES,
            };
            m.insert(url.to_owned(), later);
        });
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Wait,
    Drop,
    Say,
}

/// `ci`: the repository has checks.
fn next(pr: &PrStatus, ci: bool) -> Next {
    let green = match pr.checks.as_deref() {
        Some(checks) => checks == "SUCCESS",
        None => !ci,
    };
    if pr.state != "OPEN" {
        Next::Drop
    } else if green
        && pr.mergeable != "CONFLICTING"
        && pr.review.as_deref() != Some("CHANGES_REQUESTED")
    {
        Next::Say
    } else {
        Next::Wait
    }
}

/// What to do about the PR at `url`, and its top task.
fn look(
    c: &Core,
    url: &str,
    later: &Later,
    promised: &HashMap<String, Kept>,
) -> Result<(Next, String), CaptainError> {
    // Taken back meanwhile, or the task is gone.
    let Some(s) = standing(c, url, promised)?.filter(|s| s.against.is_empty()) else {
        return Ok((Next::Drop, String::new()));
    };
    let at = at_check(c, &s)?;
    let seen = match prs_in(url).into_iter().next() {
        Some((key, _)) => last_look(c, &key)?,
        None => None,
    };
    let fresh = seen.filter(|(at, _)| ms_from_iso(at).is_some_and(|t| t > later.since_ms));
    let next = match (fresh, &at.repo) {
        (Some((_, pr)), Some(repo)) => match next(&pr, has_checks(Path::new(repo))) {
            Next::Say if !at.done || at.unchecked => Next::Wait,
            next => next,
        },
        _ => Next::Wait,
    };
    Ok((next, s.root))
}

impl Captain {
    /// The merge of the PR at `url`, of the top task `root`, was refused for now.
    pub(super) fn merge_later(&self, url: &str, root: &str) {
        // Its news comes when the checks have passed, and says to merge it.
        if !self.done_is_held(root) {
            self.merge_refused.add(url, self.rt.clock.now_ms());
        }
    }

    /// GitHub did not answer an order. One given for when the task is done is told again once it does:
    /// the person expects no question, and nothing else brings it up (exploratory 12/25).
    pub(super) fn when_back(&self, p: &PrOrder, e: CaptainError) -> CaptainError {
        let Ok(Some(s)) = self.standing_order(p) else {
            return e;
        };
        self.merge_later(&p.url, &s.root);
        conflict(format!("{}. {HOLDS}", e.body.message.trim_end()))
    }

    pub(super) async fn say_merge_now(&self) {
        let waiting: HashMap<String, Later> = self.merge_refused.0.all();
        if waiting.is_empty() || self.live().is_none() {
            return;
        }
        let now = self.rt.clock.now_ms();
        let promised = self.merge_promises.all();
        for (url, later) in waiting {
            let forget = || {
                self.merge_refused.0.update(|m| {
                    m.remove(&url);
                });
            };
            if now - later.since_ms > FORGET_MS {
                forget();
                continue;
            }
            if later.told {
                continue;
            }
            match self.store.query(|c| look(c, &url, &later, &promised)) {
                Ok((Next::Wait, _)) => {}
                Ok((Next::Drop, _)) => forget(),
                Ok((Next::Say, root)) => {
                    let run = self.to_merge(&root).unwrap_or_default();
                    let text = format!("Nothing is in the way of merging {url} any more.");
                    if self.tell_kept(&text, &run, later.since_ms).await {
                        self.merge_refused.0.update(|m| {
                            if let Some(l) = m.get_mut(&url).filter(|l| **l == later) {
                                l.told = true;
                            }
                        });
                    }
                }
                Err(e) => tracing::warn!(url, error = %e, "a PR to be merged was not looked at"),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_goes_on_when_github_has_nothing_against_it() {
        let pr = |checks: Option<&str>, mergeable: &str| PrStatus {
            state: "OPEN".into(),
            draft: true,
            checks: checks.map(str::to_owned),
            review: None,
            mergeable: mergeable.into(),
            head_sha: "a".into(),
            base_ref: "main".into(),
            merge_commit: None,
        };
        assert_eq!(next(&pr(Some("SUCCESS"), "MERGEABLE"), true), Next::Say);
        assert_eq!(next(&pr(None, "MERGEABLE"), false), Next::Say);
        assert_eq!(next(&pr(None, "MERGEABLE"), true), Next::Wait);
        assert_eq!(next(&pr(Some("PENDING"), "MERGEABLE"), true), Next::Wait);
        assert_eq!(next(&pr(Some("SUCCESS"), "CONFLICTING"), true), Next::Wait);
        let merged = PrStatus {
            state: "MERGED".into(),
            ..pr(Some("SUCCESS"), "UNKNOWN")
        };
        assert_eq!(next(&merged, true), Next::Drop);
    }

    #[test]
    fn a_pr_that_is_refused_again_and_again_costs_no_turn_each_time() {
        let home = tempfile::tempdir().unwrap();
        let refused = Refused::new(home.path());
        let told = |n: i64| {
            refused.add("u", n);
            refused.0.get("u").unwrap().told
        };
        assert_eq!((1..=6).map(told).filter(|t| !t).count(), 5);
        assert!(Refused::new(home.path()).0.get("u").unwrap().told);
    }
}
