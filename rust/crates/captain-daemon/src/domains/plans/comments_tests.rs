//! #663: a plan approved with open comments gives them to its agents, not to Captain as well.

use captain_core::RunRole;
use serde_json::json;

use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, settle};

fn sent(h: &Harness) -> Vec<String> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Relay(t) | RunCall::Notify(t) => Some(t),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn approving_with_open_comments_hands_them_to_the_agents_only() {
    let h = Harness::new(true).await;
    let captain = h.agent(RunRole::Captain, None);
    let call = |method: &'static str, params: serde_json::Value| {
        let (h, captain) = (&h, &captain);
        async move {
            h.call_as(captain, method, params, CallOptions::default())
                .await
                .unwrap()
        }
    };
    let root = call(
        "task.create",
        json!({"title": "plan", "brief": "b", "acceptance": "a"}),
    )
    .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    call(
        "plan.setProse",
        json!({"id": root, "prose": "### Goal\nship it", "expectVersion": 0}),
    )
    .await;
    call("plan.submit", json!({"id": root})).await;
    h.ok(
        "comment.add",
        json!({"taskId": root, "field": "brief", "quote": "b", "body": "which b?"}),
    )
    .await;
    // Approved inside the batch window: the comment must not reach Captain too.
    let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
        .await;
    settle().await;
    h.domains.comments.flush().await;
    settle().await;
    let all = sent(&h);
    assert!(
        !all.iter().any(|t| t.starts_with("[plan comments]")),
        "{all:?}"
    );
    let approved = all
        .iter()
        .find(|t| t.contains("was approved"))
        .expect("approval note");
    assert!(
        approved.contains("1 open comment thread(s) now go to the agents"),
        "{approved}"
    );
    // The agent that runs it finds the thread in its brief.
    let brief = h.ok("task.brief", json!({"id": root})).await["brief"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(brief.contains("which b?"), "{brief}");
}
