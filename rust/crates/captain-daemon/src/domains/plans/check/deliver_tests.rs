use captain_core::{RunRole, RunState};
use serde_json::{Value, json};

use super::super::tests::{checker, notes, run_state, split, starts};
use crate::caller::Caller;
use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, settle};

async fn as_run(h: &Harness, who: &Caller, method: &str, params: Value) -> Value {
    h.call_as(who, method, params, CallOptions::default())
        .await
        .unwrap_or_else(|e| panic!("{method}: {e:?}"))
}

/// A check of `root`, asked for by `by` (the person when `None`), that ends with a finding on each
/// of `on`.
async fn checked(h: &Harness, root: &str, by: Option<&Caller>, on: &[&str]) {
    let params = json!({"id": root});
    let out = match by {
        Some(c) => as_run(h, c, "plan.check", params).await,
        None => h.ok("plan.check", params).await,
    };
    let run = out["runId"].as_str().unwrap().to_owned();
    let me = checker(&run, root);
    for task in on {
        let p = json!({"taskId": task, "kind": "order", "body": "add a dependency"});
        as_run(h, &me, "plan.finding", p).await;
    }
    as_run(h, &me, "plan.checked", json!({"summary": "nearly"})).await;
    settle().await;
}

fn sent_to(h: &Harness, run: &str) -> Vec<String> {
    let calls = h.runs.calls().into_iter();
    calls
        .filter_map(|c| match c {
            RunCall::Send(to, t) if to == run => Some(t),
            _ => None,
        })
        .collect()
}

fn to_captain(h: &Harness) -> Vec<String> {
    let calls = h.runs.calls().into_iter();
    calls
        .filter_map(|c| match c {
            RunCall::Notify(t) => Some(t),
            _ => None,
        })
        .collect()
}

/// Luke 12/24: "you need not show me these, let the leader handle them". Nobody was told before.
#[tokio::test]
async fn a_split_the_person_made_gets_a_leader_for_its_findings() {
    let h = Harness::new(true).await;
    let (root, child) = split(&h).await;
    checked(&h, &root, None, &[&child]).await;
    let leader = starts(&h).pop().unwrap();
    assert_eq!(
        (leader.role, leader.task_id.as_deref()),
        (RunRole::Leader, Some(root.as_str()))
    );
    for part in [
        "Keep their split",
        "plan check done: 1 finding. nearly",
        "The findings are yours to deal with",
        "This plan is approved",
    ] {
        assert!(leader.brief.contains(part), "{part}: {}", leader.brief);
    }
    let task = h.ok("task.get", json!({"id": root})).await;
    assert!(task["task"]["leaderRunId"].is_string());
    let n = notes(&h, &root);
    assert!(n.iter().any(|n| n.contains("a leader was started")));
    assert!(to_captain(&h).is_empty());
}

#[tokio::test]
async fn a_sound_split_starts_nobody() {
    let h = Harness::new(true).await;
    let (root, _) = split(&h).await;
    checked(&h, &root, None, &[]).await;
    assert_eq!(starts(&h).len(), 1);
    assert!(to_captain(&h).is_empty());
}

#[tokio::test]
async fn the_live_leader_gets_the_findings_whoever_asked() {
    let h = Harness::new(true).await;
    let (root, child) = split(&h).await;
    let leader = h.agent(RunRole::Leader, Some(&root)).run.unwrap().id;
    let captain = h.agent(RunRole::Captain, None);
    checked(&h, &root, Some(&captain), &[&child]).await;
    let heard = sent_to(&h, &leader).join("\n");
    assert!(heard.contains("Leave none open"), "{heard}");
    assert!(heard.contains("--route-to user"), "{heard}");
    assert_eq!(starts(&h).len(), 1, "no second leader");
    // Captain asked: it hears that, and not to go through them.
    let captain = to_captain(&h).join("\n");
    assert!(
        captain.contains("leader deals with the findings"),
        "{captain}"
    );
}

#[tokio::test]
async fn a_draft_the_person_split_gets_a_leader_that_also_submits_it() {
    let h = Harness::new(true).await;
    let root = h
        .ok("task.create", json!({"title": "r", "phase": "draft"}))
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.ok(
        "task.create",
        json!({"title": "c", "phase": "draft", "parentId": root}),
    )
    .await;
    checked(&h, &root, None, &[&root]).await;
    let leader = starts(&h).pop().unwrap();
    assert_eq!(leader.role, RunRole::Leader);
    assert!(leader.brief.contains("You plan this task first"));
    assert!(leader.brief.contains("submit it as above"));
}

/// A paused tree gets no leader, and its findings have nowhere else to go.
#[tokio::test]
async fn captain_is_the_fallback() {
    let h = Harness::new(true).await;
    let (root, child) = split(&h).await;
    let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    h.ok(
        "task.update",
        json!({"id": root, "expectVersion": v, "patch": {"intent": "blocked"}}),
    )
    .await;
    checked(&h, &root, None, &[&child]).await;
    assert_eq!(starts(&h).len(), 1);
    let heard = to_captain(&h).join("\n");
    assert!(
        heard.contains("The findings are yours to deal with"),
        "{heard}"
    );
}

#[tokio::test]
async fn a_leader_that_leaves_a_finding_open_hears_it_once() {
    let h = Harness::new(true).await;
    let (root, child) = split(&h).await;
    let me = h.agent(RunRole::Leader, Some(&root));
    let leader = me.run.clone().unwrap().id;
    checked(&h, &root, None, &[&root, &child]).await;
    let reminded = |h: &Harness| {
        let sent = sent_to(h, &leader);
        sent.iter().filter(|t| t.contains("still open")).count()
    };
    // The end of the turn it was in when the message came.
    run_state(&h, &leader, RunState::Idle).await;
    assert_eq!(reminded(&h), 0);
    let threads = h.ok("comment.list", json!({"rootId": root})).await["threads"].clone();
    as_run(
        &h,
        &me,
        "comment.resolve",
        json!({"threadId": threads[0]["id"]}),
    )
    .await;
    run_state(&h, &leader, RunState::Working).await;
    run_state(&h, &leader, RunState::Idle).await;
    assert_eq!(reminded(&h), 1);
    assert!(sent_to(&h, &leader).pop().unwrap().contains("1 plan check"));
    run_state(&h, &leader, RunState::Working).await;
    run_state(&h, &leader, RunState::Idle).await;
    assert_eq!(reminded(&h), 1);
}
