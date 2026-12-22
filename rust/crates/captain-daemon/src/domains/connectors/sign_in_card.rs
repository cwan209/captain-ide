//! A connector whose sign-in ended for good (its refresh token expired or was revoked): only the
//! person can sign in again, and agents' calls fail until then, so they get one Needs-you card.

use std::sync::Arc;

use captain_core::domains::asks::{AskListParams, DismissParams};
use captain_core::{Ask, AskKind, AskState, CreateAskParams};
use captain_protocol::CaptainError;

use super::Connectors;
use crate::store::Store;

/// How a card starts: how it is found again. The name's own characters never include a quote.
fn lead(name: &str) -> String {
    format!("Sign in to the connector \"{name}\" again.")
}

fn open_cards(store: &Store, name: &str) -> Result<Vec<Ask>, CaptainError> {
    let lead = lead(name);
    let mut items = store
        .query(|c| {
            c.ask_list(&AskListParams {
                state: Some(AskState::Open),
                route_to: Some("user".into()),
                limit: Some(200),
                ..AskListParams::default()
            })
        })?
        .items;
    items.retain(|a| a.kind == AskKind::Stuck && a.author == "system" && a.body.starts_with(&lead));
    Ok(items)
}

/// What the connectors page and the agent's failed call say. No reason from the server in it: the
/// text also tells whether the person was already told.
pub(super) fn ended(name: &str) -> String {
    format!("the sign-in has expired or was revoked; sign in again (capi connector login {name})")
}

impl Connectors {
    /// Where cards go. Set once, when the daemon is wired; without it there are none.
    pub fn plug_cards(&self, store: Arc<Store>) {
        let _ = self.cards.set(store);
    }

    /// One open card per connector, however many calls fail.
    pub(super) fn ask_to_sign_in(&self, name: &str) {
        let Some(store) = self.cards.get() else {
            return;
        };
        let raised = open_cards(store, name).and_then(|open| {
            if !open.is_empty() {
                return Ok(());
            }
            let p = CreateAskParams {
                body: format!(
                    "{} Its sign-in has expired or was revoked, so agents cannot use it. Sign in on the Connectors page or run `capi connector login {name}`; this card closes by itself.",
                    lead(name)
                ),
                kind: Some(AskKind::Stuck),
                route_to: Some("user".into()),
                ..CreateAskParams::default()
            };
            store.command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
            Ok(())
        });
        if let Err(e) = raised {
            tracing::warn!(connector = name, error = %e, "could not ask the person to sign in again");
        }
    }

    /// Signed in again, or removed: nothing left to ask.
    pub(super) fn close_sign_in_card(&self, name: &str, reason: &str) {
        let Some(store) = self.cards.get() else {
            return;
        };
        let closed = open_cards(store, name).and_then(|open| {
            for a in open {
                let p = DismissParams {
                    id: a.id,
                    reason: Some(reason.to_owned()),
                };
                store.command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
            }
            Ok(())
        });
        if let Err(e) = closed {
            tracing::warn!(connector = name, error = %e, "sign-in card not closed");
        }
    }
}
