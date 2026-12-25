//! Which approvals make a card.

use captain_core::{CaptainMessageKind, Origin};

use super::*;

/// Quoll's list of PRs in the chat.
fn list(h: &H, text: &str) {
    let run = live_run(&h.store, None, RunRole::Captain);
    let say = |kind: CaptainMessageKind, body: &str| {
        let p = json!({"runId": run.id, "turnId": "u_1", "origin": Origin::CaptainSay, "kind": kind, "body": body});
        let p = serde_json::from_value(p).unwrap();
        let add =
            |c: &mut captain_core::Core, ctx: &captain_core::Ctx| c.captain_add_message(ctx, &p);
        h.store.command_as("captain", add).unwrap().message.id
    };
    let id = say(CaptainMessageKind::AssistantText, text);
    say(CaptainMessageKind::Event, &format!("pr-list {id} -"));
}

#[tokio::test(start_paused = true)]
async fn an_approval_makes_one_card_and_none_when_quolls_list_has_the_pr() {
    let h = H::new().await;
    h.watch(json!({"source": "gh", "match": {}, "actions": [{"do": "ask_user"}]}));
    list(
        &h,
        "1. [#12](https://github.com/acme/app/pull/12) 等 bob 复审",
    );
    let open = json!({"state": "OPEN"});
    // The helper names #12 in every summary: the reviewer says which PR it is.
    let bare = |who: &str| {
        let said = format!("approved by @{who}");
        change("pr.approved", "approved@r1", &said, json!({}))
    };
    let words = |who: &str| {
        let said = format!("approved by @{who} with a comment");
        change(
            "pr.commented",
            "review@r1",
            &said,
            json!({"approves": true}),
        )
    };
    let asks = "new review by @bob";
    let asks = change("pr.commented", "review@r2", asks, json!({"approves": true}));
    let items = ["acme/app#12", "acme/app#13", "acme/app#14"].map(|k| (k, open.clone()));
    h.observe(
        &items,
        &[
            ("acme/app#12", bare("bob")),
            ("acme/app#12", words("bob")),
            ("acme/app#12", asks),
            ("acme/app#13", bare("kim")),
            ("acme/app#13", words("kim")),
            ("acme/app#14", bare("ann")),
        ],
    );
    wait().await;
    let mut cards: Vec<String> = h.open_asks().into_iter().map(|a| a.body).collect();
    cards.sort();
    let first: Vec<&str> = cards.iter().filter_map(|b| b.lines().next()).collect();
    assert_eq!(
        first,
        [
            "PR acme/app#12: approved by @ann",
            "PR acme/app#12: approved by @kim with a comment",
            "PR acme/app#12: new review by @bob",
        ]
    );
}
