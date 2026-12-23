//! The card about a PR's conflict goes when there is nothing left to do for the person.

use super::*;

const KEY: &str = "acme/app#12";

fn snap(mergeable: &str, head: &str) -> Value {
    json!({"state": "OPEN", "draft": false, "title": "Waiting list", "checks": null,
        "reviewDecision": null, "mergeable": mergeable, "headRef": head, "headSha": "abc",
        "comments": []})
}

/// The open card about the conflict of a PR on branch `head`.
async fn with_card(h: &H, head: &str) {
    h.watch(json!({"source": "gh", "match": {"kind": {"eq": "pr.conflict"}}, "actions": [{"do": "ask_user"}]}));
    let said = change(
        "pr.conflict",
        "conflict@abc",
        "conflicts with its base",
        json!({}),
    );
    h.observe(&[(KEY, snap("CONFLICTING", head))], &[(KEY, said)]);
    wait().await;
    assert_eq!(h.open_asks().len(), 1);
}

async fn after_a_poll(h: &H, mergeable: &str, head: &str) -> usize {
    // The card must be older than the look at the PR.
    h.rt.clock.advance(1000);
    h.observe(&[(KEY, snap(mergeable, head))], &[]);
    wait().await;
    h.watch.subscriptions.service.retire_finished().unwrap();
    h.open_asks().len()
}

#[tokio::test(start_paused = true)]
async fn it_goes_when_the_pr_merges_again() {
    let h = H::new().await;
    with_card(&h, "feature").await;
    assert_eq!(after_a_poll(&h, "CONFLICTING", "feature").await, 1);
    // GitHub has not worked it out yet.
    assert_eq!(after_a_poll(&h, "UNKNOWN", "feature").await, 1);
    assert_eq!(after_a_poll(&h, "MERGEABLE", "feature").await, 0);
}

#[tokio::test(start_paused = true)]
async fn it_goes_when_the_task_has_its_agent_again() {
    let h = H::new().await;
    let task = create(&h.store, json!({"title": "Waiting list"}));
    let head = format!("captain/{}", task.id);
    with_card(&h, "feature").await;
    assert_eq!(after_a_poll(&h, "CONFLICTING", &head).await, 1);
    live_run(&h.store, Some(&task.id), RunRole::Verifier);
    assert_eq!(after_a_poll(&h, "CONFLICTING", &head).await, 1);
    live_run(&h.store, Some(&task.id), RunRole::Worker);
    assert_eq!(after_a_poll(&h, "CONFLICTING", &head).await, 0);
}

#[tokio::test(start_paused = true)]
async fn the_one_of_shipping_goes_when_the_pr_merges_again() {
    let h = H::new().await;
    h.watch(json!({"source": "gh", "match": {"kind": {"eq": "pr.merged"}}, "actions": [{"do": "ask_user"}]}));
    let task = create(&h.store, json!({"title": "Waiting list"}));
    let head = format!("captain/{}", task.id);
    let ask = serde_json::from_value(json!({
        "kind": "event", "routeTo": "user", "taskId": task.id, "reason": "pr_needs_you",
        "body": format!("Task x \"Waiting list\": Its PR needs you: PR {KEY}: conflicts with its base. Reopen the task and say what to do, or fix the PR yourself.\nhttps://github.com/acme/app/pull/12"),
    }))
    .unwrap();
    h.store
        .command_as("system", |c, ctx| c.ask_create(ctx, &ask))
        .unwrap();
    live_run(&h.store, Some(&task.id), RunRole::Worker);
    assert_eq!(after_a_poll(&h, "CONFLICTING", &head).await, 1);
    assert_eq!(after_a_poll(&h, "MERGEABLE", &head).await, 0);
}

/// An agent that did not act when it was told got the person a card, and it stayed after the agent
/// had solved the conflict after all.
#[tokio::test(start_paused = true)]
async fn the_one_about_a_silent_agent_goes_when_the_pr_merges_again() {
    let h = H::new().await;
    let task = create(&h.store, json!({"title": "Waiting list", "noRepo": true}));
    let head = format!("captain/{}", task.id);
    live_run(&h.store, Some(&task.id), RunRole::Worker);
    h.watch(json!({"taskId": task.id, "match": {"kind": {"eq": "pr.conflict"}}, "actions": [{"do": "wake_run"}]}));
    let said = change(
        "pr.conflict",
        "conflict@abc",
        "conflicts with its base",
        json!({}),
    );
    h.observe(&[(KEY, snap("CONFLICTING", &head))], &[(KEY, said)]);
    wait().await;
    h.rt.clock.advance(5_000);
    tokio::time::sleep(Duration::from_millis(300)).await;
    wait().await;
    assert_eq!(h.open_asks().len(), 1);
    assert_eq!(after_a_poll(&h, "CONFLICTING", &head).await, 1);
    assert_eq!(after_a_poll(&h, "MERGEABLE", &head).await, 0);
}
