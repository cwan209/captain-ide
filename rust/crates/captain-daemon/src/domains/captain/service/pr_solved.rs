//! "合了吧，有冲突你解决", from the merge that GitHub refused until the conflict is solved. The words
//! allow both steps after that: the task's commits go to the PR, and the PR is merged. Each took one
//! more click, though a card had said "不再问你" (real Claude, 12/26).

use std::path::Path;

use captain_core::Core;
use captain_protocol::{CaptainError, ErrorCode};

use super::Captain;
use super::pr::{Given, PrOrder, Seen, merge, spoken};
use super::pr_green::{Green, Kept, said_after, since, unopposed};
use crate::domains::captain::pr_words::{keeps_off, solves_only, urls};
use crate::domains::sources::pace::PrMoved;
use crate::domains::sources::pr_checks::sees_only;

/// What the chat agent does while the order is kept.
const HOLDS: &str = "The person's words hold until this PR is merged: no card, neither for the commits nor for the merge. Have the conflict solved in a task whose commits go to this PR (`capi task push-to-pr`), and once they are there and the checks have passed run this again with the same --words";

/// Whether GitHub refused a merge because of a conflict.
fn is_conflict(e: &CaptainError) -> bool {
    let why = e.body.message.to_lowercase();
    e.body.code == ErrorCode::Conflict
        && [
            "not mergeable",
            "cannot be cleanly created",
            "merge conflict",
        ]
        .iter()
        .any(|w| why.contains(w))
}

impl Captain {
    /// Merges the PR of `p`. When a conflict is in the way and the order says to solve it, the order
    /// is kept.
    pub(super) async fn merge_or_keep(
        &self,
        p: &PrOrder,
        given: &Given,
        seen: &Seen,
        own: bool,
    ) -> Result<bool, CaptainError> {
        let e = match merge(&p.url, seen, own).await {
            Err(e) if given.solves && is_conflict(&e) => e,
            done => return done,
        };
        if self.merge_green.keep(&p.url, given, &p.words) {
            self.rt.bus.emit(&PrMoved);
        }
        Err(e.with_hint(HOLDS))
    }
}

/// Whether the person ordered the merge of the PR at `url` with its conflicts solved, or told Quoll to
/// solve those of this PR, and nothing they wrote since is against it.
pub(in crate::domains) fn is_to_be_solved(
    home: &Path,
    c: &Core,
    url: &str,
    now_ms: i64,
) -> Result<bool, CaptainError> {
    match Green::new(home).kept(url, now_ms).filter(|k| k.solves) {
        Some(kept) => still_ours(c, &kept, url),
        None => says_to_solve_it(c, url, now_ms),
    }
}

/// Whether nothing they wrote after `kept` takes it back or keeps Quoll off the PR: "冲突我自己解决" and
/// a click on "另开一个 PR" have no word about merging (exploratory TQ133, 12/26).
fn still_ours(c: &Core, kept: &Kept, url: &str) -> Result<bool, CaptainError> {
    let (items, cards) = since(c)?;
    let off = (said_after(kept, &items, &cards).iter()).any(|said| keeps_off(said, url));
    Ok(!off && unopposed(c, kept, url)?)
}

/// "#6 能合的话给我张卡片，有冲突你直接解决，别再问我" orders no merge yet, and yet they were asked whether the
/// solution may go to #6 (real Claude, 12/26).
fn says_to_solve_it(c: &Core, url: &str, now_ms: i64) -> Result<bool, CaptainError> {
    let (items, _) = since(c)?;
    let newest = (items.iter().rev())
        .filter(|m| spoken(m, &items))
        .find(|m| solves_only(&m.body, url));
    let Some(said) = newest.and_then(|m| Kept::of(m, now_ms)) else {
        return Ok(false);
    };
    // Another repository may have a PR of that number.
    let known = items.iter().any(|m| urls(&m.body).contains(url)) || sees_only(c, url)?;
    Ok(known && still_ours(c, &said, url)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_conflict_keeps_it() {
        let said = |code, why: &str| is_conflict(&CaptainError::new(code, why));
        assert!(said(
            ErrorCode::Conflict,
            "GitHub refused: X Pull request acme/app#14 is not mergeable: the merge commit cannot be cleanly created."
        ));
        assert!(!said(
            ErrorCode::Conflict,
            "GitHub refused: the base branch policy prohibits the merge."
        ));
        assert!(!said(
            ErrorCode::Internal,
            "GitHub could not be reached: not mergeable"
        ));
    }
}
