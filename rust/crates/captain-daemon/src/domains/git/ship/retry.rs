//! "Try again" on the card about finished work that did not go out: what was in the way (a dirty
//! checkout, a file, a login) is the person's to clear, and once it is, delivering the work must not
//! take a command (seen in the real app, 12/22). Only a network that was away is tried again without
//! it (`offline.rs`): a checkout can be clean for a moment while the person still works in it.

use captain_core::{Ask, AskKind};
use captain_protocol::AskReason;
use serde_json::Value;

use super::ShipTrees;
use super::unfinished::CARD_MARK;
use super::unverified::{UNVERIFIED_MARK, says_deliver};
use crate::events::{Committed, PublishedEvent};

/// The answer such a card offers. The desktop card shows it in the person's language and sends
/// these words.
pub(super) const RETRY: &str = "Try again";

/// Whether `ship.rs` raised the card; by its text when it is from before cards had a reason.
fn is_ours(ask: &Ask) -> bool {
    [
        AskReason::WorkNotDelivered,
        AskReason::WorkOffered,
        AskReason::SubmoduleNotPushed,
        AskReason::PrNeedsYou,
    ]
    .iter()
    .any(|r| ask.is_for(*r))
        || (ask.reason.is_none()
            && (ask.body.contains(CARD_MARK) || ask.body.contains(UNVERIFIED_MARK)))
}

/// Not by the card's options: cards of daemons before this one had none.
fn asks_again(ask: &Ask) -> bool {
    ask.kind == AskKind::Event
        && ask.author == "system"
        && is_ours(ask)
        && (ask.answer.as_deref().map(str::trim) == Some(RETRY) || says_deliver(ask))
}

/// The cards of a batch that were answered.
pub(super) fn answered(batch: &Committed) -> Vec<String> {
    let is =
        |e: &&PublishedEvent| e.json.get("type").and_then(Value::as_str) == Some("ask.answered");
    batch
        .0
        .iter()
        .filter(is)
        .map(|e| e.entity_id.clone())
        .collect()
}

impl ShipTrees {
    /// The tasks to deliver after these answers.
    pub(super) fn to_retry(&self, asks: &[String]) -> Vec<String> {
        asks.iter()
            .filter_map(|id| self.store.query(|c| c.ask_get(id)).ok())
            .filter(|got| asks_again(&got.ask))
            .filter_map(|got| got.ask.task_id)
            .collect()
    }

    pub(super) async fn retry(&self, task: &str) {
        self.waits.begin_last(task);
        // What is still in the way raises a new card.
        if let Err(e) = self.ship(task).await {
            tracing::error!(task, error = %e, "shipping a finished tree again failed");
        }
        self.look_how_it_lands(task).await;
    }
}

#[cfg(test)]
#[path = "retry_tests.rs"]
mod tests;
