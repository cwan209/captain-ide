//! A workspace Claude does not trust yet (dogfood #393): Captain cannot start there, and the TUI's
//! Captain pane only said so and retried. Now the person gets a Needs-you card; answering it "trust"
//! (信任 / y / yes) is their decision to trust that folder for Claude, which the daemon writes. Any
//! other answer leaves it to them (open `claude` there once). Only the workspace itself, never
//! another directory: everything else stays the person's own call (spike §8).

use captain_core::domains::asks::{AskListParams, DismissParams};
use captain_core::{Ask, AskKind, AskState, CreateAskParams, Run, RunState};

use super::Captain;
use crate::domains::runs::service::BLOCKED_AT_TRUST;

fn held_at_trust(run: &Run) -> bool {
    run.state == RunState::Queued && run.last_signal.as_deref() == Some(BLOCKED_AT_TRUST)
}

/// Starts the card's body; the TUI matches it to word the card in Chinese.
pub(super) const TRUST_ASK_MARK: &str = "Claude has not been trusted in the workspace ";

fn body(workspace: &str) -> String {
    format!(
        "{TRUST_ASK_MARK}{workspace}, so Captain cannot start. Answer `trust` to trust this folder for Claude, or open `claude` there once and choose \"Yes, I trust this folder\"."
    )
}

/// The person's answer said yes.
fn says_trust(answer: &str) -> bool {
    let a = answer.trim().to_lowercase();
    ["trust", "y", "yes", "信任", "是", "好", "ok"]
        .contains(&a.trim_end_matches(['.', '。', '!', '！']))
}

impl Captain {
    /// Called while the workspace is untrusted. True when the person answered the card with a
    /// yes and trust is now written; otherwise makes sure one card is open and returns false.
    pub(super) async fn workspace_trust_answered(&self) -> bool {
        let ws = self.opts.workspace.clone();
        let want = body(&ws);
        let list = |state| {
            self.store
                .query(|c| {
                    c.ask_list(&AskListParams {
                        state: Some(state),
                        route_to: Some("user".into()),
                        limit: Some(200),
                        ..AskListParams::default()
                    })
                })
                .map(|p| p.items)
                .unwrap_or_default()
        };
        let yes = list(AskState::Answered)
            .iter()
            .any(|a| a.body == want && a.answer.as_deref().is_some_and(says_trust));
        if yes {
            return self.runs.grant_person_trust(&ws).await;
        }
        if list(AskState::Open).iter().any(|a| a.body == want) {
            return false;
        }
        let p = CreateAskParams {
            body: want,
            kind: Some(AskKind::Stuck),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        if let Err(e) = self
            .store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        {
            tracing::warn!(error = %e, "could not ask the person to trust the workspace");
        }
        false
    }

    /// After every start of Captain: held at the trust check, the person gets the card; started,
    /// a card left open from before (trusted outside Captain) goes.
    pub(super) async fn settle_trust_card(&self, run: &Run) {
        if held_at_trust(run) {
            self.workspace_trust_answered().await;
            return;
        }
        let want = body(&self.opts.workspace);
        let open = self
            .store
            .query(|c| {
                c.ask_list(&AskListParams {
                    state: Some(AskState::Open),
                    route_to: Some("user".into()),
                    limit: Some(200),
                    ..AskListParams::default()
                })
            })
            .map(|p| p.items)
            .unwrap_or_default();
        for a in open.into_iter().filter(|a| a.body == want) {
            let p = DismissParams {
                id: a.id,
                reason: Some("Captain started".to_owned()),
            };
            if let Err(e) = self
                .store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))
            {
                tracing::warn!(error = %e, "workspace trust card not closed");
            }
        }
    }

    pub(super) fn is_trust_card(&self, ask: &Ask) -> bool {
        ask.body == body(&self.opts.workspace)
    }

    /// The person answered an ask. On the workspace trust card with a yes, trust is written and a
    /// Captain held at the trust check starts again with what it was given, instead of waiting for
    /// the next message (desktop acceptance 12/20: Captain stayed stuck after "trust").
    pub(super) async fn on_trust_answered(&self, ask: &Ask) {
        if !self.is_trust_card(ask) || !ask.answer.as_deref().is_some_and(says_trust) {
            return;
        }
        let _g = self.serial.lock().await;
        if !self.runs.grant_person_trust(&self.opts.workspace).await {
            tracing::warn!("workspace trust answered but not written");
            return;
        }
        let Some(held) = self.live().filter(held_at_trust) else {
            return;
        };
        // The held run's prompt goes again as the launch brief: its turn stays open for it.
        let waiting = self.lock().chat.waiting();
        self.stop_for_switch(Some(&held)).await;
        self.lock().chat.rewait(waiting);
        let brief = self.lock().launch_brief.clone();
        if let Err(e) = self.launch(&brief, self.opts.terminal_default).await {
            tracing::warn!(error = %e, "captain: start after the trust card failed");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yes_in_either_language() {
        for a in ["trust", "Trust", " y ", "yes.", "信任", "信任。", "好"] {
            assert!(says_trust(a), "{a}");
        }
        for a in ["no", "", "don't trust", "稍后"] {
            assert!(!says_trust(a), "{a}");
        }
        assert!(body("/w").starts_with(TRUST_ASK_MARK));
    }
}
