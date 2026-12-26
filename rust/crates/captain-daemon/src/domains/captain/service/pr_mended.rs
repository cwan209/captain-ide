//! "#41 还要改" and later "都合了吧": the change comes first. Made-up sentences (12/26) showed that such an
//! order took #41 along as it was, also when nobody had touched it since.

use std::collections::BTreeMap;
use std::path::Path;

use captain_core::CaptainMessage;
use captain_protocol::CaptainError;

use super::pr::{PrOrder, Seen, card_hint, conflict, spoken, squeezed};
use super::pr_grew::grew;
use crate::clock::ms_from_iso;
use crate::domains::captain::pr_words::{Action, Said, to_mend};
use crate::domains::text::clip;

/// What they want changed in a PR before it is merged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Wish {
    at: i64,
    words: String,
}

/// The change they asked for in the PR at `url` before the message `id`, which orders the merge of
/// several. `open` and `titles` as for the order.
pub(super) fn wish(
    items: &[CaptainMessage],
    id: &str,
    url: &str,
    (open, titles): (&BTreeMap<String, String>, &BTreeMap<String, String>),
) -> Option<Wish> {
    let end = items.iter().position(|m| m.id == id)?;
    // The row of a click has Quoll's question in it.
    let mine: Vec<&CaptainMessage> = items[..end]
        .iter()
        .filter(|m| spoken(m, items) && !m.body.starts_with("Answer to your question "))
        .collect();
    let said = Said {
        words: &items[end].body,
        mine: mine.iter().map(|m| m.body.as_str()).collect(),
        open: open.keys().cloned().collect(),
        titles: titles.clone(),
        ..Said::default()
    };
    let m = mine.get(to_mend(&said, url)?)?;
    Some(Wish {
        at: ms_from_iso(&m.created_at)?,
        words: clip(&squeezed(&m.body), 200),
    })
}

/// An error while nothing but the default branch came into the PR since `wish`.
pub(super) async fn met(
    home: &Path,
    p: &PrOrder,
    seen: &Seen,
    wish: Option<&Wish>,
) -> Result<(), CaptainError> {
    let Some(wish) = wish.filter(|_| p.action == Action::Merge) else {
        return Ok(());
    };
    if grew(home, &p.url, seen, (wish.at, true)).await? {
        return Ok(());
    }
    Err(conflict(format!(
        "Not done: they wrote about this PR before: \"{}\", and nothing was pushed to it since.",
        wish.words
    ))
    .with_hint(card_hint(p)))
}
