//! Quoll's own card that offers to merge a PR, once the PR is merged. The person did it on GitHub,
//! and the card went on asking (a day with real Claude, 12/24).

use captain_core::{Ask, AskKind, Core};
use captain_protocol::CaptainError;

use crate::domains::captain::pr_words::{Action, card_refusal};
use crate::domains::sources::pr_checks::last_seen;
use crate::domains::subscriptions::pr_links::prs_in;

/// The PR `ask` offers to merge, approve or close, as its source names it: one of its options is an
/// order that `captain.pr` would carry out. Any other question may be about a merged PR.
pub(super) fn offered(ask: &Ask) -> Option<String> {
    if ask.kind != AskKind::Question || ask.author != "captain" {
        return None;
    }
    let (key, url) = prs_in(&ask.body).into_iter().next()?;
    let orders = |option: &String| {
        [Action::Merge, Action::Approve, Action::Close]
            .into_iter()
            .any(|a| card_refusal(&ask.body, option, a, &url, None).is_none())
    };
    ask.options.iter().any(orders).then_some(key)
}

/// Why the card about the PR `key` has nothing left to ask, if so. Not for one that is closed: it
/// may be open again since the source looked.
pub(super) fn settled(c: &Core, key: &str) -> Result<Option<&'static str>, CaptainError> {
    let merged = last_seen(c, key)?.is_some_and(|s| s.state == "MERGED");
    Ok(merged.then_some("the PR is merged"))
}

#[cfg(test)]
mod tests {
    use captain_core::domains::sources::{ObserveParams, ObservedItem};
    use serde_json::json;

    use super::super::landing::tests::Setup;
    use super::*;

    const PR: &str = "https://github.com/a/b/pull/1";

    fn card(body: &str, author: &str, options: &[&str]) -> Ask {
        serde_json::from_value(json!({
            "id": "a_1", "author": author, "kind": "question", "body": body, "routeTo": "user",
            "options": options, "state": "open", "createdAt": "2026-12-24T08:00:00.000Z",
        }))
        .unwrap()
    }

    #[test]
    fn only_an_offer_to_do_it_counts() {
        let offer = |body: &str, author: &str, options: &[&str]| {
            offered(&card(body, author, options)).is_some()
        };
        let merge = format!("现在合并 [#1 Spacing]({PR}) 吗？");
        assert!(offer(&merge, "captain", &["合并", "先不合"]));
        assert!(!offer(&merge, "run:r_1", &["合并", "先不合"]));
        assert!(!offer("Merge it?", "captain", &["Merge", "Leave it"]));
        let after = format!("{PR} is merged. Delete its branch?");
        assert!(!offer(&after, "captain", &["Delete", "Keep"]));
        let two = format!("Merge {PR} or https://github.com/a/b/pull/2?");
        assert!(!offer(&two, "captain", &["Merge", "Leave it"]));
    }

    #[tokio::test]
    async fn the_card_goes_when_the_pr_is_merged() {
        let s = Setup::new();
        let source = serde_json::from_value(json!({"name": "gh", "kind": "github-pr"})).unwrap();
        let source =
            s.st.command_as("user", |c, ctx| c.source_add(ctx, &source))
                .unwrap()
                .source
                .id;
        let seen = |state: &str| {
            let p = ObserveParams {
                source: source.clone(),
                items: vec![ObservedItem {
                    key: "a/b#1".into(),
                    snapshot: json!({"state": state}),
                    version: None,
                }],
                changes: Vec::new(),
                keep: Vec::new(),
            };
            let by = format!("source:{source}");
            s.st.command_as(&by, |c, ctx| c.source_observe(ctx, &p))
                .unwrap();
        };
        for (body, options) in [
            (format!("Merge {PR}?"), ["Merge", "Leave it"]),
            (format!("Which colour for {PR}?"), ["Red", "Blue"]),
        ] {
            let p =
                json!({"kind": "question", "body": body, "routeTo": "user", "options": options});
            let p = serde_json::from_value(p).unwrap();
            s.st.command_as("captain", |c, ctx| c.ask_create(ctx, &p))
                .unwrap();
        }
        for (state, left) in [("OPEN", 2), ("CLOSED", 2), ("MERGED", 1)] {
            seen(state);
            s.ship.close_settled_cards().await.unwrap();
            assert_eq!(s.open_cards().len(), left, "{state}");
        }
        assert!(s.open_cards()[0].body.starts_with("Which colour"));
    }
}
