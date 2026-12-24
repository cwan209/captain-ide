#![allow(clippy::many_single_char_names)]
//! Luke 12/21: a draft tree's plan is written by its leader, not Captain. The leader started on
//! the draft (its brief: `scheduler/leader_guide.rs`) submits like Captain, hears the send-back and the person's
//! comments, cannot approve anything before the person does, and leads the tree after.

use captain_core::RunRole;
use captain_core::domains::tasks::SetLeaderParams;
use captain_protocol::ErrorCode;
use serde_json::{Value, json};

use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, settle};

fn sent_to(h: &Harness, run: &str) -> Vec<String> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Send(to, t) if to == run => Some(t),
            _ => None,
        })
        .collect()
}

fn to_captain(h: &Harness) -> Vec<String> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Relay(t) | RunCall::Notify(t) => Some(t),
            _ => None,
        })
        .collect()
}

async fn as_leader(h: &Harness, l: &crate::caller::Caller, method: &str, params: Value) -> Value {
    h.call_as(l, method, params, CallOptions::default())
        .await
        .unwrap_or_else(|e| panic!("{method}: {e:?}"))
}

#[tokio::test]
async fn the_draft_trees_leader_writes_and_submits_its_plan() {
    let h = Harness::new(true).await;
    let root = h
        .ok(
            "task.create",
            json!({"title": "KV cache", "brief": "b", "acceptance": "a", "phase": "draft"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    // `run.start --role leader` on the draft (the runs domain is not in this harness): a live
    // leader run on the tree, recorded as its leader.
    let l = h.agent(RunRole::Leader, Some(&root));
    let run = l.run.as_ref().unwrap().id.clone();
    let p = SetLeaderParams {
        id: root.clone(),
        run_id: run.clone(),
    };
    h.store
        .command_as("system", |c, ctx| c.task_set_leader(ctx, &p))
        .unwrap();

    let child = as_leader(
        &h,
        &l,
        "task.create",
        json!({"title": "engine", "brief": "b", "acceptance": "a", "parentId": root, "phase": "draft"}),
    )
    .await["task"]
        .clone();
    // Nothing is approved before the person approves the whole plan.
    let e = h
        .call_as(
            &l,
            "plan.approve",
            json!({"id": child["id"], "expectVersion": child["version"]}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Forbidden);
    // Like Captain, it cannot submit subtasks without prose.
    let e = h
        .call_as(
            &l,
            "plan.submit",
            json!({"id": root}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Validation);
    as_leader(
        &h,
        &l,
        "plan.setProse",
        json!({"id": root, "prose": "### Goal\nship it", "expectVersion": 0}),
    )
    .await;
    let review = as_leader(&h, &l, "plan.submit", json!({"id": root})).await["ask"].clone();
    assert_eq!(review["kind"], "plan_review");

    // The person's comment and send-back go to the leader, not Captain.
    h.ok(
        "comment.add",
        json!({"taskId": child["id"], "field": "brief", "quote": "b", "body": "which b?"}),
    )
    .await;
    h.domains.comments.flush().await;
    settle().await;
    h.ok(
        "ask.answer",
        json!({"id": review["id"], "text": "too coarse"}),
    )
    .await;
    settle().await;
    let heard = sent_to(&h, &run).join("\n");
    assert!(heard.contains("which b?"), "{heard}");
    assert!(heard.contains("too coarse"), "{heard}");
    assert!(
        !to_captain(&h)
            .iter()
            .any(|t| t.contains("which b?") || t.contains("too coarse")),
        "Captain heard it too"
    );

    // Approved: the same leader leads it, no second one.
    let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
        .await;
    settle().await;
    let task = h.ok("task.get", json!({"id": root})).await;
    assert_eq!(task["task"]["leaderRunId"], json!(run));
}

#[tokio::test]
async fn a_plan_its_leader_kept_whole_is_sent_back_to_it() {
    let h = Harness::new(true).await;
    let root = h
        .ok(
            "task.create",
            json!({"title": "Typo", "brief": "b", "acceptance": "a", "phase": "draft"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let l = h.agent(RunRole::Leader, Some(&root));
    let run = l.run.as_ref().unwrap().id.clone();
    let p = SetLeaderParams {
        id: root.clone(),
        run_id: run.clone(),
    };
    h.store
        .command_as("system", |c, ctx| c.task_set_leader(ctx, &p))
        .unwrap();
    // No subtasks: the only draft is the root the person created.
    let review = as_leader(&h, &l, "plan.submit", json!({"id": root})).await["ask"].clone();
    h.ok(
        "ask.answer",
        json!({"id": review["id"], "text": "say which file"}),
    )
    .await;
    settle().await;
    let heard = sent_to(&h, &run).join("\n");
    assert!(heard.contains("say which file"), "{heard}");
}

/// Exploratory test 12/23: with the leader gone, the root the person created was the only draft, so
/// the plan passed for the person's own and their note went to nobody. Sent to Captain it was no
/// better: Captain did nothing with it (12/24). The leader is resumed.
#[tokio::test]
async fn a_note_on_a_plan_whose_leader_is_gone_wakes_it() {
    let h = Harness::new(true).await;
    let root = h
        .ok(
            "task.create",
            json!({"title": "Typo", "brief": "b", "acceptance": "a", "phase": "draft"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let l = h.agent(RunRole::Leader, Some(&root));
    let run = l.run.as_ref().unwrap().id.clone();
    let review = as_leader(&h, &l, "plan.submit", json!({"id": root})).await["ask"].clone();
    let end = serde_json::from_value(json!({"id": run, "to": "exited", "confidence": "certain"}))
        .unwrap();
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &end))
        .unwrap();
    h.ok(
        "ask.answer",
        json!({"id": review["id"], "text": "say which file"}),
    )
    .await;
    settle().await;
    let heard = sent_to(&h, &run).join("\n");
    assert!(heard.contains("say which file"), "{heard}");
}

/// The send-back lists the open comments, so one still waiting to go out is not sent again.
#[tokio::test]
async fn a_comment_written_just_before_a_send_back_reaches_the_leader_once() {
    let h = Harness::new(true).await;
    let root = h
        .ok(
            "task.create",
            json!({"title": "Typo", "brief": "b", "acceptance": "a", "phase": "draft"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let l = h.agent(RunRole::Leader, Some(&root));
    let run = l.run.as_ref().unwrap().id.clone();
    let review = as_leader(&h, &l, "plan.submit", json!({"id": root})).await["ask"].clone();
    h.ok(
        "comment.add",
        json!({"taskId": root, "field": "node", "body": "make it smaller"}),
    )
    .await;
    settle().await;
    h.ok("ask.answer", json!({"id": review["id"], "text": "revise"}))
        .await;
    settle().await;
    h.domains.comments.flush().await;
    settle().await;
    let heard = sent_to(&h, &run).join("\n");
    assert_eq!(heard.matches("make it smaller").count(), 1, "{heard}");
}
