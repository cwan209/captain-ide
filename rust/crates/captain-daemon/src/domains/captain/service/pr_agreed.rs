//! Words to be posted that wait on a card, and the person who says "post it" in the chat instead of
//! clicking (`pr_words/agreed.rs`).

use captain_core::domains::asks::DismissParams;
use captain_core::{Ask, AskListParams, AskState, CaptainMessage};
use captain_protocol::CaptainError;

use super::Captain;
use super::pr::{FRESH_MS, PrOrder, spoken, squeezed};
use crate::clock::ms_from_iso;
use crate::domains::captain::pr_words::{Action, about, agrees_to};

/// The person's newest message, when it says to post what one of the `open` cards shows, and that is
/// what `p` posts.
pub(super) fn agreed(
    items: &[CaptainMessage],
    open: &[Ask],
    p: &PrOrder,
    now_ms: i64,
) -> Option<String> {
    let text = p.text.as_deref().filter(|_| p.action == Action::Comment)?;
    let said = items.iter().rfind(|m| spoken(m, items))?;
    let words = squeezed(&p.words);
    let fresh = ms_from_iso(&said.created_at).is_some_and(|t| now_ms - t <= FRESH_MS);
    if !fresh || words.is_empty() || !squeezed(&said.body).contains(&words) {
        return None;
    }
    // One made after their words is not what they agreed to.
    let seen = |a: &&Ask| a.author == "captain" && a.created_at < said.created_at;
    let (mine, others): (Vec<&Ask>, Vec<&Ask>) =
        (open.iter().filter(seen)).partition(|a| about(&a.body, &p.url, text).is_some());
    let shown = about(&mine.first()?.body, &p.url, text)?;
    let others: Vec<&str> = others.iter().map(|a| a.body.as_str()).collect();
    agrees_to(&said.body, &shown, &p.url, &others).then(|| said.id.clone())
}

impl Captain {
    pub(super) fn open_cards(&self) -> Result<Vec<Ask>, CaptainError> {
        self.store.query(|c| {
            c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                route_to: Some("user".into()),
                ..AskListParams::default()
            })
        })
    }

    /// `text` stands on the PR now: a card that still asks for it would post it twice.
    pub(super) fn close_cards_for(&self, url: &str, text: &str) -> Result<(), CaptainError> {
        for a in self.open_cards()? {
            if a.author != "captain" || about(&a.body, url, text).is_none() {
                continue;
            }
            let p = DismissParams {
                id: a.id.clone(),
                reason: Some("the person said so in the chat, and it is posted".into()),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        }
        Ok(())
    }
}
