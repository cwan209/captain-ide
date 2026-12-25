//! The PR whose checks the person waits for: they said so in the chat, or it is the one thing the
//! last list of PRs left open.

use captain_core::domains::captain::CaptainHistoryParams;
use captain_core::{CaptainMessage, CaptainMessageKind, Core, Origin};
use captain_protocol::CaptainError;

use super::pr_list::{LOOK_BACK, PASSED, how, prs_named};
use crate::clock::ms_from_iso;
use crate::domains::captain::pr_words::awaits_checks;
use crate::domains::sources::pr_checks::last_seen;
use crate::domains::sources::pr_status::PrStatus;
use crate::domains::subscriptions::service::fence;

/// Whether the open PR `key`, whose checks passed at `at`, is what the person waited for: the list
/// was sent before that, and named no other PR that can be merged. #5 was to be merged "once its
/// checks pass", and nobody said when they had (real Claude, 12/25). With more to merge the next
/// list says it.
pub(super) fn is_awaited(
    c: &Core,
    list: &CaptainMessage,
    key: &str,
    at: i64,
) -> Result<bool, CaptainError> {
    let ready = |pr: &PrStatus| {
        pr.state == "OPEN" && pr.review.as_deref() != Some("CHANGES_REQUESTED") && how(pr) == PASSED
    };
    if ms_from_iso(&list.created_at).is_none_or(|sent| at <= sent)
        || !last_seen(c, key)?.is_some_and(|pr| ready(&pr))
    {
        return Ok(false);
    }
    for other in prs_named(c, &list.body)? {
        if other != key && last_seen(c, &other)?.is_some_and(|pr| ready(&pr)) {
            return Ok(false);
        }
    }
    Ok(true)
}

fn told(key: &str) -> String {
    format!("The checks of {key} have passed, and the person waits for that.")
}

/// What the chat agent reads when the checks of the open PR `key` passed at `at`, after the person
/// asked in the chat to hear it, once for each time they ask. `None` when they did not.
pub(super) fn asked_for(c: &Core, key: &str, at: i64) -> Result<Option<String>, CaptainError> {
    let page = c.captain_history(&CaptainHistoryParams {
        limit: Some(LOOK_BACK),
        cursor: None,
    })?;
    let typed = |m: &&CaptainMessage| m.kind == CaptainMessageKind::UserText;
    let told = told(key);
    for m in page.items.iter().rev().filter(typed) {
        if m.body.contains(&told) {
            return Ok(None);
        }
        let before = ms_from_iso(&m.created_at).is_some_and(|said| said < at);
        if m.origin != Origin::User || !before || !awaits_checks(&m.body, key) {
            continue;
        }
        let Some(pr) = last_seen(c, key)?.filter(|pr| pr.state == "OPEN") else {
            return Ok(None);
        };
        // They ran again since: the next time they pass counts.
        if pr.checks.as_deref() != Some("SUCCESS") {
            return Ok(None);
        }
        let now = match how(&pr) {
            PASSED => String::new(),
            other => format!(" But it {other}."),
        };
        return Ok(Some(format!(
            "{told}{now} They wrote:\n{}\nTell them now, in one line, and do what else they asked for then.",
            fence("the person", &m.body, 600)
        )));
    }
    Ok(None)
}
