use captain_core::RunRole;
use serde_json::{Value, json};

use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, settle};

async fn task(h: &Harness, intent: Option<&str>) -> String {
    let id = h
        .ok(
            "task.create",
            json!({"title": "build", "brief": "b", "acceptance": "a", "phase": "approved"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    if let Some(i) = intent {
        set(h, &id, i).await;
    }
    id
}

async fn set(h: &Harness, id: &str, intent: &str) {
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    h.ok(
        "task.update",
        json!({"id": id, "expectVersion": v, "patch": {"intent": intent}}),
    )
    .await;
}

fn comment(line: u32, body: &str) -> Value {
    json!({"path": "src/a.rs", "side": "new", "line": line, "endLine": line + 1,
        "quote": "let n = 3;\nlet m = 4;", "body": body})
}

fn sent(h: &Harness) -> Vec<(String, String)> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Send(run, text) => Some((run, text)),
            _ => None,
        })
        .collect()
}

async fn intent(h: &Harness, id: &str) -> Value {
    h.ok("task.get", json!({"id": id})).await["task"]["intent"].clone()
}

#[tokio::test]
async fn several_comments_reach_the_worker_as_one_message() {
    let h = Harness::new(true).await;
    let t = task(&h, None).await;
    let run = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
    let out = h
        .ok(
            "comment.review",
            json!({"taskId": t, "comments": [comment(3, "why 3?"), comment(9, "rename m")]}),
        )
        .await;
    assert_eq!(out["to"], "agent");
    assert_eq!(out["runId"], json!(run));
    assert_eq!(out["reopened"], false);
    assert_eq!(out["threads"][0]["code"]["line"], 3);
    assert_eq!(out["threads"][0]["state"], "open");
    settle().await;
    h.domains.comments.flush().await;
    let all = sent(&h);
    assert_eq!(all.len(), 1, "{all:?}");
    let (to, text) = &all[0];
    assert_eq!(to, &run);
    for want in [
        "left 2 comment(s)",
        "src/a.rs:3-4:",
        "  > let n = 3;",
        "  why 3?",
        "rename m",
    ] {
        assert!(text.contains(want), "{want} in {text}");
    }
}

#[tokio::test]
async fn a_finished_task_is_reopened_and_a_paused_one_refuses() {
    let h = Harness::new(true).await;
    for settled in ["done", "cancelled"] {
        let t = task(&h, None).await;
        h.agent(RunRole::Worker, Some(&t));
        set(&h, &t, settled).await;
        let p = json!({"taskId": t, "comments": [comment(1, "x")]});
        let before = sent(&h).len();
        assert_eq!(h.ok("comment.review", p).await["reopened"], true);
        assert_eq!(intent(&h, &t).await, "todo");
        assert_eq!(sent(&h).len(), before + 1);
    }
    let t = task(&h, Some("blocked")).await;
    let refused = h
        .user(
            "comment.review",
            json!({"taskId": t, "comments": [comment(1, "x")]}),
        )
        .await;
    assert!(refused.is_err());
    let left = h.ok("comment.list", json!({"taskId": t})).await;
    assert_eq!(left["threads"], json!([]), "nothing half written");
}

#[tokio::test]
async fn a_repeated_call_sends_nothing_twice() {
    let h = Harness::new(true).await;
    let t = task(&h, None).await;
    h.agent(RunRole::Worker, Some(&t));
    let user = crate::caller::Caller::user();
    for _ in 0..2 {
        let opts = CallOptions {
            idempotency_key: Some("k1".into()),
            ..CallOptions::default()
        };
        let p = json!({"taskId": t, "comments": [comment(1, "once")]});
        h.call_as(&user, "comment.review", p, opts).await.unwrap();
    }
    assert_eq!(sent(&h).len(), 1);
}

#[tokio::test]
async fn without_an_agent_yet_they_are_in_the_next_ones_brief() {
    let h = Harness::new(true).await;
    let t = task(&h, None).await;
    let out = h
        .ok(
            "comment.review",
            json!({"taskId": t, "comments": [comment(3, "why 3?")]}),
        )
        .await;
    assert_eq!(
        (&out["to"], &out["runId"]),
        (&json!("next_run"), &Value::Null)
    );
    let brief = h.ok("task.brief", json!({"id": t})).await["brief"].to_string();
    assert!(
        brief.contains("the diff, src/a.rs:3-4") && brief.contains("why 3?"),
        "{brief}"
    );
}

#[tokio::test]
async fn a_reply_in_a_thread_goes_to_the_agent_and_leaves_the_task_finished() {
    let h = Harness::new(true).await;
    let t = task(&h, None).await;
    let run = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
    let out = h
        .ok(
            "comment.review",
            json!({"taskId": t, "comments": [comment(3, "why 3?")]}),
        )
        .await;
    set(&h, &t, "done").await;
    h.ok(
        "comment.reply",
        json!({"threadId": out["threads"][0]["id"], "body": "and 4?"}),
    )
    .await;
    settle().await;
    h.domains.comments.flush().await;
    let all = sent(&h);
    assert_eq!(all.len(), 2, "{all:?}");
    assert_eq!(all[1].0, run);
    assert!(all[1].1.contains("replied to comments on the diff") && all[1].1.contains("and 4?"));
    assert_eq!(intent(&h, &t).await, "done");
}
