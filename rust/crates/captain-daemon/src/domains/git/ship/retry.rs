//! "Try again" on the card about finished work that did not go out: what was in the way (a dirty
//! checkout, a file, a login) is the person's to clear, and once it is, delivering the work must not
//! take a command (seen in the real app, 12/22). Only a network that was away is tried again without
//! it (`offline.rs`): a checkout can be clean for a moment while the person still works in it.

use std::sync::Arc;

use captain_core::{Ask, AskKind};
use serde_json::Value;

use super::ShipTrees;
use super::unfinished::CARD_MARK;
use super::unverified::{UNVERIFIED_MARK, says_deliver};
use crate::events::Committed;

/// The answer such a card offers. The desktop card shows it in the person's language and sends
/// these words.
pub(super) const RETRY: &str = "Try again";

/// Not by the card's options: cards of daemons before this one had none.
fn asks_again(ask: &Ask) -> bool {
    ask.kind == AskKind::Event
        && ask.author == "system"
        && (ask.body.contains(CARD_MARK) || ask.body.contains(UNVERIFIED_MARK))
        && (ask.answer.as_deref().map(str::trim) == Some(RETRY) || says_deliver(ask))
}

impl ShipTrees {
    pub(super) fn on_retry(self: &Arc<Self>, batch: &Committed) {
        let answered = batch
            .0
            .iter()
            .filter(|e| e.json.get("type").and_then(Value::as_str) == Some("ask.answered"));
        for e in answered {
            let (me, id) = (Arc::clone(self), e.entity_id.clone());
            tokio::spawn(async move { me.retry(&id).await });
        }
    }

    pub(super) async fn retry(&self, ask_id: &str) {
        let Ok(got) = self.store.query(|c| c.ask_get(ask_id)) else {
            return;
        };
        let Some(task) = got.ask.task_id.clone().filter(|_| asks_again(&got.ask)) else {
            return;
        };
        self.waits.begin_last(&task);
        // What is still in the way raises a new card.
        if let Err(e) = self.ship(&task).await {
            tracing::error!(task, error = %e, "shipping a finished tree again failed");
        }
    }
}

#[cfg(test)]
#[path = "retry_tests.rs"]
mod tests;
