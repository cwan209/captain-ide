//! PRs that no task of Quoll made are not the person's to hear about here.

use captain_core::domains::wiki::ArtifactAddParams;

use super::*;
use crate::domains::sources::defaults::GLOBAL_PR_KINDS;

const KEY: &str = "acme/app#12";

fn snap(head: &str) -> Value {
    json!({"state": "OPEN", "draft": false, "title": "Resize", "checks": "FAILURE",
        "reviewDecision": null, "mergeable": "MERGEABLE", "headRef": head, "headSha": "abc",
        "comments": []})
}

fn asks_about_all(h: &H, actor: &str) {
    h.watch_as(
        actor,
        json!({"source": "gh", "match": {"kind": {"in": GLOBAL_PR_KINDS}}, "actions": [{"do": "ask_user"}]}),
    );
}

async fn cards_after_red_ci(h: &H, head: &str) -> usize {
    h.observe(&[(KEY, snap(head))], &[(KEY, ci_failed(head))]);
    wait().await;
    h.open_asks().len()
}

#[tokio::test(start_paused = true)]
async fn the_default_watch_makes_no_card_about_any_of_its_kinds() {
    let h = H::new().await;
    asks_about_all(&h, "system");
    // Of a task in another home.
    let head = format!("captain/t_{}", "a".repeat(32));
    for head in ["claude/other", &head] {
        for kind in GLOBAL_PR_KINDS {
            let key = format!("{kind}@{head}");
            let said = change(kind, &key, "news", json!({"headRef": head}));
            h.observe(&[(KEY, snap(head))], &[(KEY, said)]);
            wait().await;
        }
    }
    assert!(h.open_asks().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_watch_of_the_persons_own_still_asks() {
    for actor in ["user", "captain"] {
        let h = H::new().await;
        asks_about_all(&h, "system");
        asks_about_all(&h, actor);
        assert_eq!(cards_after_red_ci(&h, "claude/other").await, 1);
        h.rt.clock.advance(1000);
        h.observe(&[(KEY, snap("claude/other"))], &[]);
        h.watch.subscriptions.service.retire_finished().unwrap();
        assert_eq!(h.open_asks().len(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn a_pr_named_in_the_sources_config_still_asks() {
    let h = H::new().await;
    asks_about_all(&h, "system");
    h.ok(
        "source.set",
        json!({"source": "gh", "config": {"prs": [KEY]}}),
    )
    .await;
    assert_eq!(cards_after_red_ci(&h, "claude/other").await, 1);
}

/// Whatever its branch is called, and when nobody mends it any more.
#[tokio::test(start_paused = true)]
async fn a_pr_of_a_task_still_asks() {
    let h = H::new().await;
    asks_about_all(&h, "system");
    let t = create(&h.store, json!({"title": "Resize"}));
    let pr = ArtifactAddParams {
        task_id: t.id,
        kind: "pr".into(),
        ref_: URL.into(),
        title: None,
        state: None,
    };
    h.store
        .command_as("system", |c, ctx| c.artifact_add(ctx, &pr))
        .unwrap();
    assert_eq!(cards_after_red_ci(&h, "resize-by-hand").await, 1);
    h.rt.clock.advance(1000);
    h.observe(&[(KEY, snap("resize-by-hand"))], &[]);
    h.watch.subscriptions.service.retire_finished().unwrap();
    assert_eq!(h.open_asks().len(), 1);
}

/// The cards an older Quoll made go with the first look after the update.
#[tokio::test(start_paused = true)]
async fn cards_from_before_go_away() {
    let h = H::new().await;
    asks_about_all(&h, "system");
    let ask = serde_json::from_value(json!({
        "kind": "event", "routeTo": "user",
        "body": format!("PR {KEY}: CI failed on abc\n{URL}\nFailed checks: `mac-mini`"),
    }))
    .unwrap();
    h.store
        .command_as(&format!("source:{}", h.source), |c, ctx| {
            c.ask_create(ctx, &ask)
        })
        .unwrap();
    assert_eq!(h.open_asks().len(), 1);
    h.rt.clock.advance(1000);
    h.observe(&[(KEY, snap("claude/other"))], &[]);
    h.watch.subscriptions.service.retire_finished().unwrap();
    assert!(h.open_asks().is_empty());
}
