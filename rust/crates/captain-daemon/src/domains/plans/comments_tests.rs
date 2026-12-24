//! #663: a plan approved with open comments gives them to its agents, not to Captain as well.

use std::sync::Arc;
use std::time::Duration;

use captain_core::RunRole;
use serde_json::json;

use super::CommentRouting;
use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, live_run, settle};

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

/// Real-Claude day, 12/23: the leader answered a finding and left it for the person, who approved.
/// It stayed open as if the person had written it, and told the worker to address it.
#[tokio::test]
async fn approving_settles_the_findings_the_person_said_nothing_about() {
    let h = Harness::new(true).await;
    let captain = h.agent(RunRole::Captain, None);
    let as_captain = |method: &'static str, params: serde_json::Value| {
        let (h, captain) = (&h, &captain);
        async move {
            h.call_as(captain, method, params, CallOptions::default())
                .await
                .unwrap()
        }
    };
    let root = as_captain(
        "task.create",
        json!({"title": "plan", "brief": "b", "acceptance": "a"}),
    )
    .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    as_captain("plan.submit", json!({"id": root})).await;
    let checker = h.agent(RunRole::Verifier, Some(&root));
    let mut threads = Vec::new();
    for body in ["too coarse", "no order"] {
        let p = serde_json::from_value(
            json!({"taskId": root, "field": "node", "body": body, "label": "gap"}),
        )
        .unwrap();
        let t = h
            .store
            .command_as(&checker.actor, |c, ctx| c.comment_add(ctx, &p))
            .unwrap();
        threads.push(t.thread.id.clone());
    }
    h.ok(
        "comment.reply",
        json!({"threadId": threads[1], "body": "do fix this"}),
    )
    .await;
    let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
        .await;
    settle().await;
    let open = h
        .ok("comment.list", json!({"rootId": root, "state": "open"}))
        .await["threads"]
        .clone();
    assert_eq!(open.as_array().unwrap().len(), 1, "{open}");
    assert_eq!(open[0]["id"], threads[1]);
    let brief = h.ok("task.brief", json!({"id": root})).await["brief"].to_string();
    assert!(
        brief.contains("do fix this") && !brief.contains("too coarse"),
        "{brief}"
    );
}

/// Exploratory C15 (12/23): the comment was stored, and Captain restarted before it was told.
#[tokio::test]
async fn a_comment_the_last_daemon_did_not_send_is_the_next_ones() {
    let h = Harness::new(true).await;
    let captain = h.agent(RunRole::Captain, None);
    let made = h
        .call_as(
            &captain,
            "task.create",
            json!({"title": "plan", "brief": "b", "acceptance": "a"}),
            CallOptions::default(),
        )
        .await
        .unwrap();
    let id = made["task"]["id"].as_str().unwrap();
    std::fs::create_dir_all(&h.rt.config.home).unwrap();
    let say = async |body: &str| {
        let params = json!({"taskId": id, "field": "brief", "quote": "b", "body": body});
        h.ok("comment.add", params).await;
        settle().await;
    };
    // What the next daemon would find.
    let missed = || {
        let (rt, st) = (Arc::clone(&h.rt), Arc::clone(&h.store));
        let next = CommentRouting::new(rt, st, Arc::clone(&h.domains.asks));
        next.unheard().unwrap().len()
    };
    say("told").await;
    h.domains.comments.flush().await;
    assert_eq!(missed(), 0);

    say("not told").await;
    assert_eq!(missed(), 1);
    h.domains.comments.flush().await;
    assert_eq!(missed(), 0);
}

/// Real Claude, 12/23: sent 8 s after the first comment, the leader rewrote the plan while the
/// person was still writing the other four.
#[tokio::test(start_paused = true)]
async fn a_plan_under_review_waits_for_the_persons_other_comments() {
    let h = Harness::new(true).await;
    let captain = h.agent(RunRole::Captain, None);
    let new = json!({"title": "plan", "brief": "b", "acceptance": "a"});
    let made = h
        .call_as(&captain, "task.create", new, CallOptions::default())
        .await
        .unwrap();
    let root = made["task"]["id"].as_str().unwrap().to_owned();
    let submit = json!({"id": root});
    h.call_as(&captain, "plan.submit", submit, CallOptions::default())
        .await
        .unwrap();
    let says =
        |body: &'static str| json!({"taskId": root, "field": "brief", "quote": "b", "body": body});
    let told = || {
        let all = sent(&h);
        all.into_iter()
            .filter(|t| t.starts_with("[plan comments]"))
            .collect::<Vec<_>>()
    };
    h.ok("comment.add", says("first")).await;
    settle().await;
    tokio::time::sleep(Duration::from_secs(40)).await;
    h.ok("comment.add", says("second")).await;
    settle().await;
    tokio::time::sleep(Duration::from_secs(40)).await;
    assert!(told().is_empty(), "{:?}", told());
    tokio::time::sleep(Duration::from_secs(21)).await;
    settle().await;
    let told = told();
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("first") && told[0].contains("second"));
}

#[tokio::test]
async fn approving_tells_the_leader_what_still_waits() {
    let h = Harness::new(true).await;
    let captain = h.agent(RunRole::Captain, None);
    let new = json!({"title": "plan", "brief": "b", "acceptance": "a"});
    let made = h
        .call_as(&captain, "task.create", new, CallOptions::default())
        .await
        .unwrap();
    let root = made["task"]["id"].as_str().unwrap().to_owned();
    h.agent(RunRole::Leader, Some(&root));
    let submit = json!({"id": root});
    h.call_as(&captain, "plan.submit", submit, CallOptions::default())
        .await
        .unwrap();
    let said = json!({"taskId": root, "field": "brief", "quote": "b", "body": "which b?"});
    h.ok("comment.add", said).await;
    settle().await;
    let told = || {
        let calls = h.runs.calls().into_iter();
        calls
            .filter(|c| format!("{c:?}").contains("which b?"))
            .count()
    };
    assert_eq!(told(), 0);
    let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
        .await;
    settle().await;
    assert_eq!(told(), 1, "{:?}", h.runs.calls());
}

/// Exploratory round 21 (12/23): its agent was started over before the batch went out, and Captain
/// got the comment.
#[tokio::test]
async fn a_comment_goes_to_the_run_that_took_over() {
    let h = Harness::new(true).await;
    let task = json!({"title": "t", "brief": "b", "acceptance": "a", "phase": "approved"});
    let made = h.ok("task.create", task).await;
    let id = made["task"]["id"].as_str().unwrap();
    let old = live_run(&h.store, Some(id), RunRole::Worker).id;
    let params = json!({"taskId": id, "field": "brief", "quote": "b", "body": "use ZEBRA"});
    h.ok("comment.add", params).await;
    settle().await;
    let gone = serde_json::from_value(
        json!({"id": old, "to": "exited", "confidence": "certain", "signal": "process:exit"}),
    )
    .unwrap();
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &gone))
        .unwrap();
    let new = live_run(&h.store, Some(id), RunRole::Worker).id;
    h.domains.comments.flush().await;
    let calls = h.runs.calls();
    let to: Vec<&str> = calls
        .iter()
        .filter_map(|c| match c {
            RunCall::Send(to, t) if t.contains("use ZEBRA") => Some(to.as_str()),
            RunCall::Relay(t) if t.contains("use ZEBRA") => Some("captain"),
            _ => None,
        })
        .collect();
    assert_eq!(to, [new.as_str()]);
}

/// Luke 12/24: a comment on the plan as a whole. Named by the top task alone, it read as one on
/// that task's own title.
#[tokio::test]
async fn a_comment_on_the_top_task_of_a_plan_is_on_the_whole_plan() {
    let h = Harness::new(true).await;
    let mut ids = Vec::new();
    for title in ["plan", "part"] {
        let parent = ids.first().cloned().unwrap_or(serde_json::Value::Null);
        let mut p = json!({"title": title, "phase": "draft"});
        if !parent.is_null() {
            p["parentId"] = parent;
        }
        ids.push(h.ok("task.create", p).await["task"]["id"].clone());
    }
    let leader = live_run(&h.store, ids[0].as_str(), RunRole::Leader).id;
    for (id, body) in ids.iter().zip(["more layers", "too big"]) {
        let p = json!({"taskId": id, "field": "node", "body": body});
        h.ok("comment.add", p).await;
    }
    settle().await;
    h.domains.comments.flush().await;
    settle().await;
    let told = h.runs.calls().into_iter().find_map(|c| match c {
        RunCall::Send(to, t) if to == leader => Some(t),
        _ => None,
    });
    let told = told.expect("the leader hears it");
    assert!(told.contains("the whole plan of \"plan\""), "{told}");
    assert!(!told.contains("the whole plan of \"part\""), "{told}");
}
