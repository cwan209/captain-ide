//! An order to merge a PR once its checks have passed, carried out when they have.

use captain_core::CaptainMessage;
use captain_protocol::CaptainError;

use super::Captain;
use super::pr::{PrOrder, Seen, conflict, spoken, squeezed};
use crate::domains::captain::pr_words::{Action, awaits_checks, once_passed};
use crate::domains::sources::pr_checks::last_seen;
use crate::domains::sources::pr_status::pr_key_of;

/// The chat and the order as they read once the checks have passed, and the person's message that
/// has the condition; `None` when the message that `p` rests on has none.
pub(super) fn after_checks(
    items: &[CaptainMessage],
    p: &PrOrder,
) -> Option<(Vec<CaptainMessage>, PrOrder, CaptainMessage)> {
    let words = squeezed(&p.words);
    if p.action != Action::Merge || words.is_empty() {
        return None;
    }
    let holds = |m: &&CaptainMessage| spoken(m, items) && squeezed(&m.body).contains(&words);
    let said = items.iter().rev().find(holds)?;
    let plain = once_passed(&said.body)?;
    let mut read = items.to_vec();
    read.iter_mut()
        .filter(|m| m.id == said.id)
        .for_each(|m| m.body.clone_from(&plain));
    let order = PrOrder {
        url: p.url.clone(),
        action: p.action,
        words: plain,
        text: None,
    };
    Some((read, order, said.clone()))
}

impl Captain {
    /// Refuses while the checks of the commit that `seen` has as its newest have not passed.
    pub(super) fn passed_as_asked(
        &self,
        url: &str,
        seen: &Seen,
        said: &str,
    ) -> Result<(), CaptainError> {
        let key = pr_key_of(url).unwrap_or_default();
        let status = self.store.query(|c| last_seen(c, &key))?;
        // One seen before the last push says nothing about what would be merged.
        let checks = status
            .filter(|s| s.head_sha == seen.head_ref_oid)
            .and_then(|s| s.checks);
        let what = match checks.as_deref() {
            Some("SUCCESS") => return Ok(()),
            Some("FAILURE" | "ERROR") => "one has failed",
            _ => "they have not yet, as far as Quoll has seen",
        };
        let then = if awaits_checks(said, &key) {
            "You get a message as soon as they have: run this again then. Do not ask the person"
        } else {
            "Run this again when they have. Do not ask the person"
        };
        Err(conflict(format!(
            "Not done: the person wants this merged once its checks have passed, and {what}."
        ))
        .with_hint(then.to_owned()))
    }
}
