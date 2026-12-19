//! A workspace Claude does not trust yet (dogfood #393): Captain cannot start there, and the TUI's
//! Captain pane only said so and retried. Now the person gets a Needs-you card; answering it "trust"
//! (信任 / y / yes) is their decision to trust that folder for Claude, which the daemon writes. Any
//! other answer leaves it to them (open `claude` there once). Only the workspace itself, never
//! another directory: everything else stays the person's own call (spike §8).

use captain_core::domains::asks::AskListParams;
use captain_core::{AskKind, AskState, CreateAskParams};

use super::Captain;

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
