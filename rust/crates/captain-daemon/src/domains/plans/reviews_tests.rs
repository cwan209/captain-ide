#![allow(clippy::many_single_char_names)]
use super::*;
use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, settle};
use serde_json::json;

fn relayed(h: &Harness) -> Vec<String> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Relay(t) => Some(t),
            _ => None,
        })
        .collect()
}

fn notified(h: &Harness) -> Vec<String> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Notify(t) => Some(t),
            _ => None,
        })
        .collect()
}

/// Captain drafts a root with one subtask; returns the root id.
async fn captain_plan(h: &Harness) -> (crate::caller::Caller, String) {
    let captain = h.agent(RunRole::Captain, None);
    let root = h
        .call_as(
            &captain,
            "task.create",
            json!({"title": "plan", "brief": "b", "acceptance": "a"}),
            CallOptions::default(),
        )
        .await
        .unwrap()["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.call_as(
        &captain,
        "task.create",
        json!({"title": "step", "brief": "b", "acceptance": "a", "parentId": root}),
        CallOptions::default(),
    )
    .await
    .unwrap();
    (captain, root)
}

async fn write_prose(h: &Harness, captain: &crate::caller::Caller, root: &str) {
    h.call_as(
        captain,
        "plan.setProse",
        json!({"id": root, "prose": "### Goal\nship it", "expectVersion": 0}),
        CallOptions::default(),
    )
    .await
    .unwrap();
}

async fn submit(
    h: &Harness,
    captain: &crate::caller::Caller,
    params: serde_json::Value,
) -> serde_json::Value {
    let root = params["id"].as_str().unwrap().to_owned();
    let has_prose = h.ok("plan.get", json!({"id": root})).await["plan"]["prose"]
        .as_str()
        .is_some_and(|p| !p.is_empty());
    if !has_prose {
        write_prose(h, captain, &root).await;
    }
    h.call_as(captain, "plan.submit", params, CallOptions::default())
        .await
        .unwrap()["ask"]
        .clone()
}

#[tokio::test]
async fn submit_files_one_review_and_a_new_note_replaces_it() {
    let h = Harness::new(true).await;
    let (captain, root) = captain_plan(&h).await;
    let a = submit(&h, &captain, json!({"id": root})).await;
    assert_eq!(a["kind"], "plan_review");
    assert_eq!(a["routeTo"], "user");
    assert!(a["body"].as_str().unwrap().contains(PLAN_REVIEW_SEND_BACK));
    let again = submit(&h, &captain, json!({"id": root})).await;
    assert_eq!(again["id"], a["id"]);
    let noted = submit(&h, &captain, json!({"id": root, "note": "split step 2"})).await;
    assert_ne!(noted["id"], a["id"]);
    assert!(
        noted["body"]
            .as_str()
            .unwrap()
            .ends_with("\n---\nsplit step 2")
    );
    let old = h.ok("ask.list", json!({"taskId": root})).await;
    let states: Vec<_> = old["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["state"].as_str().unwrap().to_owned())
        .collect();
    assert_eq!(states, ["open", "dismissed"]);
    let e = h
        .call_as(
            &captain,
            "plan.submit",
            json!({"id": root}),
            CallOptions {
                dry_run: true,
                ..CallOptions::default()
            },
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Validation);
}

#[tokio::test]
async fn a_keyed_resubmission_with_a_new_note_is_one_idempotent_call() {
    let h = Harness::new(true).await;
    let (captain, root) = captain_plan(&h).await;
    let a = submit(&h, &captain, json!({"id": root})).await;
    let keyed = || CallOptions {
        idempotency_key: Some("k1".into()),
        ..CallOptions::default()
    };
    let params = json!({"id": root, "note": "finer"});
    let first = h
        .call_as(&captain, "plan.submit", params.clone(), keyed())
        .await
        .unwrap()["ask"]
        .clone();
    assert_ne!(first["id"], a["id"]);
    // A retry of the same call returns the same review and posts nothing more.
    let retry = h
        .call_as(&captain, "plan.submit", params, keyed())
        .await
        .unwrap()["ask"]
        .clone();
    assert_eq!(retry["id"], first["id"]);
    let all = h.ok("ask.list", json!({"taskId": root})).await;
    assert_eq!(all["items"].as_array().unwrap().len(), 2);
}

#[tokio::test]
async fn send_back_reaches_captain_and_approval_closes_the_review() {
    let h = Harness::new(true).await;
    let (captain, root) = captain_plan(&h).await;
    let a = submit(&h, &captain, json!({"id": root})).await;
    h.ok(
        "comment.add",
        json!({"taskId": root, "field": "brief", "quote": "b", "body": "which b?"}),
    )
    .await;
    h.ok("ask.answer", json!({"id": a["id"], "text": "too coarse"}))
        .await;
    settle().await;
    let sent = relayed(&h);
    let back = sent
        .iter()
        .find(|t| t.starts_with("[plan sent back]"))
        .expect("sent back");
    assert!(back.contains("too coarse"));
    assert!(back.contains("which b?"), "open comments listed: {back}");
    // The comment waiting in the batch was listed with the send back: not sent again.
    h.domains.comments.flush().await;
    settle().await;
    assert!(!relayed(&h).iter().any(|t| t.starts_with("[plan comments]")));

    let b = submit(&h, &captain, json!({"id": root, "note": "finer"})).await;
    let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
        .await;
    settle().await;
    let got = h
        .store
        .query(|c| c.ask_get(b["id"].as_str().unwrap()))
        .unwrap()
        .ask;
    assert_eq!(got.state, AskState::Answered);
    assert_eq!(got.answer.as_deref(), Some(APPROVED));
    assert!(notified(&h).iter().any(|t| t.contains("was approved")));
}

#[tokio::test]
async fn person_drafted_trees_get_no_send_back_and_comments_batch_to_captain() {
    let h = Harness::new(true).await;
    let root = h
        .ok(
            "task.create",
            json!({"title": "mine", "brief": "b", "acceptance": "a", "phase": "draft"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let captain = h.agent(RunRole::Captain, None);
    let a = submit(&h, &captain, json!({"id": root})).await;
    let body = a["body"].as_str().unwrap();
    assert!(body.contains("Comment on it in the plan page"), "{body}");
    assert!(!body.contains(PLAN_REVIEW_SEND_BACK));
    assert!(!h.domains.reviews.captain_draft(&root).unwrap());

    h.ok(
        "comment.add",
        json!({"taskId": root, "field": "title", "quote": "mine", "body": "rename"}),
    )
    .await;
    h.ok(
        "comment.add",
        json!({"taskId": root, "field": "node", "quote": "", "body": "and\nsplit"}),
    )
    .await;
    settle().await;
    assert!(relayed(&h).is_empty(), "batched, not sent at once");
    h.domains.comments.flush().await;
    let sent = relayed(&h);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].starts_with("[plan comments] The user commented on the plan:"));
    assert!(sent[0].contains("on \"mine\""));
    assert!(
        sent[0].contains("· title:\n  > mine\n  rename"),
        "{}",
        sent[0]
    );
    assert!(sent[0].contains("  and\n  split"));
}

#[tokio::test]
async fn approving_answers_a_leaders_approval_question() {
    let h = Harness::new(true).await;
    let (_, root) = captain_plan(&h).await;
    let leader = h.agent(RunRole::Leader, Some(&root));
    let ask = |body: &'static str| {
        h.call_as(
            &leader,
            "ask.create",
            json!({"body": body, "taskId": root, "routeTo": "user"}),
            CallOptions::default(),
        )
    };
    let q = ask("Please approve the drafts below").await.unwrap()["ask"]["id"].clone();
    let other = ask("Which database?").await.unwrap()["ask"]["id"].clone();
    let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
        .await;
    settle().await;
    let get = |id: &serde_json::Value| {
        h.store
            .query(|c| c.ask_get(id.as_str().unwrap()))
            .unwrap()
            .ask
    };
    let q = get(&q);
    assert_eq!(q.state, AskState::Answered);
    assert_eq!(
        q.answer.as_deref(),
        Some("Approved: the person approved this plan.")
    );
    assert_eq!(get(&other).state, AskState::Open);
}

#[tokio::test]
async fn the_net_files_a_review_when_captain_goes_idle() {
    let h = Harness::new(true).await;
    let (_, root) = captain_plan(&h).await;
    let run = h
        .store
        .query(captain_core::Core::runs_active)
        .unwrap()
        .into_iter()
        .find(|r| r.run.role == RunRole::Captain)
        .unwrap()
        .run;
    let idle = captain_core::Run {
        state: RunState::Idle,
        ..run
    };
    h.rt.bus.emit(&RunChanged(idle.clone()));
    settle().await;
    let asks = h.ok("ask.list", json!({"taskId": root})).await;
    assert!(
        asks["items"].as_array().unwrap().is_empty(),
        "a reminder first"
    );
    let notes = notified(&h);
    assert!(
        notes
            .iter()
            .any(|t| t.starts_with("[plan not submitted]") && t.contains("capi plan write")),
        "{notes:?}"
    );
    h.rt.bus.emit(&RunChanged(idle.clone()));
    settle().await;
    let asks = h.ok("ask.list", json!({"taskId": root})).await;
    assert_eq!(asks["items"].as_array().unwrap().len(), 1);
    h.rt.bus.emit(&RunChanged(idle));
    settle().await;
    let asks = h.ok("ask.list", json!({"taskId": root})).await;
    assert_eq!(
        asks["items"].as_array().unwrap().len(),
        1,
        "one open review is enough"
    );
}

#[tokio::test]
async fn a_planner_that_changes_the_tree_every_turn_is_not_reminded_for_good() {
    let h = Harness::new(true).await;
    let (_, root) = captain_plan(&h).await;
    let run = h
        .store
        .query(captain_core::Core::runs_active)
        .unwrap()
        .into_iter()
        .find(|r| r.run.role == RunRole::Captain)
        .unwrap()
        .run;
    let idle = captain_core::Run {
        state: RunState::Idle,
        ..run
    };
    let reminded = |h: &Harness| {
        let notes = notified(h);
        let ours = |t: &&String| t.starts_with("[plan not submitted]");
        notes.iter().filter(ours).count()
    };
    for turn in 0..=super::MOST_REMINDERS {
        let asks = h.ok("ask.list", json!({"taskId": root})).await;
        assert!(asks["items"].as_array().unwrap().is_empty(), "turn {turn}");
        h.rt.clock.advance(1000);
        h.ok(
            "task.create",
            json!({"title": format!("Part {turn}"), "brief": "b", "acceptance": "a", "parentId": root}),
        )
        .await;
        h.rt.bus.emit(&RunChanged(idle.clone()));
        settle().await;
    }
    assert_eq!(reminded(&h), super::MOST_REMINDERS as usize);
    let asks = h.ok("ask.list", json!({"taskId": root})).await;
    assert_eq!(asks["items"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn the_net_waits_while_the_planner_has_a_question_open() {
    let h = Harness::new(true).await;
    let (captain, root) = captain_plan(&h).await;
    let run = h
        .store
        .query(captain_core::Core::runs_active)
        .unwrap()
        .into_iter()
        .find(|r| r.run.role == RunRole::Captain)
        .unwrap()
        .run;
    let idle = captain_core::Run {
        state: RunState::Idle,
        ..run
    };
    let turn_ends = async || {
        h.rt.bus.emit(&RunChanged(idle.clone()));
        settle().await;
        let asks = h.ok("ask.list", json!({"taskId": root})).await;
        let reviews = asks["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["kind"] == "plan_review")
            .count();
        let reminders = notified(&h)
            .iter()
            .filter(|t| t.starts_with("[plan not submitted]"))
            .count();
        (reminders, reviews)
    };
    assert_eq!(turn_ends().await, (1, 0));
    let ask = h
        .call_as(
            &captain,
            "ask.create",
            json!({"body": "Which filter?", "taskId": root, "routeTo": "user"}),
            CallOptions::default(),
        )
        .await
        .unwrap()["ask"]["id"]
        .clone();
    assert_eq!(turn_ends().await, (1, 0), "waiting for the person");
    h.ok("ask.answer", json!({"id": ask, "text": "a slider"}))
        .await;
    assert_eq!(turn_ends().await, (2, 0), "a reminder first again");
    assert_eq!(turn_ends().await, (2, 1), "then the net");
}

/// A leader that got a plan back and did nothing with it left the person waiting for good.
#[tokio::test]
async fn a_plan_sent_back_to_a_leader_comes_again() {
    let h = Harness::new(true).await;
    let v = h
        .ok(
            "task.create",
            json!({"title": "T", "brief": "b", "acceptance": "a", "phase": "draft"}),
        )
        .await;
    let root = v["task"]["id"].as_str().unwrap().to_owned();
    let leader = h.agent(RunRole::Leader, Some(&root));
    let run = h.store.query(captain_core::Core::runs_active).unwrap();
    let run = run[0].run.clone();
    let idle = captain_core::Run {
        state: RunState::Idle,
        ..run
    };
    let submit = json!({"id": root});
    h.call_as(&leader, "plan.submit", submit, CallOptions::default())
        .await
        .unwrap();
    let open = async || {
        let asks = h
            .ok("ask.list", json!({"taskId": root, "state": "open"}))
            .await;
        asks["items"].as_array().unwrap().clone()
    };
    let turn_ends = async || {
        h.rt.clock.advance(1000);
        h.rt.bus.emit(&RunChanged(idle.clone()));
        settle().await;
        open().await.len()
    };
    let review = open().await[0]["id"].clone();
    h.rt.clock.advance(1000);
    h.ok("ask.answer", json!({"id": review, "text": "Split it"}))
        .await;
    assert_eq!(turn_ends().await, 0, "a reminder first");
    assert_eq!(turn_ends().await, 1, "then as it is");
}

/// After a restart Captain is idle before the leader it waits for has started again: the net filed
/// a plan without a single subtask (a day with real Claude, 12/24).
#[tokio::test]
async fn a_leader_that_waits_to_start_is_still_the_planner() {
    let h = Harness::new(true).await;
    let (_, root) = captain_plan(&h).await;
    let mut captain = h.store.query(captain_core::Core::runs_active).unwrap();
    let captain = captain.remove(0).run;
    let leader = json!({
        "taskId": root, "role": "leader", "adapter": "fake", "model": "haiku",
        "cwd": "/tmp", "runToken": "tok-waits-to-start", "logPath": "/tmp/x.log",
    });
    let leader = serde_json::from_value(leader).unwrap();
    let leader = h
        .store
        .command_as("system", |c, ctx| c.run_create(ctx, &leader))
        .unwrap()
        .run;
    assert_eq!(leader.run.state, RunState::Queued);
    let idle = captain_core::Run {
        state: RunState::Idle,
        ..captain
    };
    for _ in 0..3 {
        h.rt.bus.emit(&RunChanged(idle.clone()));
        settle().await;
    }
    let asks = h.ok("ask.list", json!({"taskId": root})).await;
    assert!(asks["items"].as_array().unwrap().is_empty());
    let notes = notified(&h);
    assert!(
        !notes.iter().any(|t| t.starts_with("[plan not submitted]")),
        "{notes:?}"
    );
}

/// Pausing a tree stops its planner mid-plan: the net then filed the half-written plan for review.
#[tokio::test]
async fn the_net_leaves_a_paused_tree_alone_until_it_is_resumed() {
    let h = Harness::new(true).await;
    let (_, root) = captain_plan(&h).await;
    let run = h
        .store
        .query(captain_core::Core::runs_active)
        .unwrap()
        .into_iter()
        .find(|r| r.run.role == RunRole::Captain)
        .unwrap()
        .run;
    let idle = captain_core::Run {
        state: RunState::Idle,
        ..run
    };
    let turn_ends = async || {
        h.rt.bus.emit(&RunChanged(idle.clone()));
        settle().await;
        let asks = h.ok("ask.list", json!({"taskId": root})).await;
        let reviews = asks["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|a| a["kind"] == "plan_review")
            .count();
        let reminders = notified(&h)
            .iter()
            .filter(|t| t.starts_with("[plan not submitted]"))
            .count();
        (reminders, reviews)
    };
    let set = async |intent: &str| {
        let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
        h.ok(
            "task.update",
            json!({"id": root, "expectVersion": v, "patch": {"intent": intent}}),
        )
        .await;
        settle().await;
    };
    set("blocked").await;
    assert_eq!(turn_ends().await, (0, 0), "paused: no reminder");
    assert_eq!(turn_ends().await, (0, 0), "paused: no review");
    set("todo").await;
    assert_eq!(turn_ends().await, (1, 0), "resumed: a reminder first");
    assert_eq!(turn_ends().await, (1, 1), "then the net");
}

#[tokio::test]
async fn captain_submits_a_split_only_with_prose() {
    let h = Harness::new(true).await;
    let (captain, root) = captain_plan(&h).await;
    let err = h
        .call_as(
            &captain,
            "plan.submit",
            json!({"id": root}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);
    assert!(err.message.contains("no prose"), "{}", err.message);
    write_prose(&h, &captain, &root).await;
    let ask = submit(&h, &captain, json!({"id": root})).await;
    assert_eq!(ask["kind"], "plan_review");
}

#[test]
fn approval_wording() {
    assert!(asks_for_approval("Please APPROVE the drafts"));
    assert!(asks_for_approval("请批准"));
    assert!(!asks_for_approval("which db?"));
}

/// The card stayed on a draft someone set to done, asking to approve it (exploratory test 12/23).
#[tokio::test]
async fn a_draft_set_to_done_waits_for_no_review() {
    let h = Harness::new(true).await;
    let (captain, root) = captain_plan(&h).await;
    let ask = submit(&h, &captain, json!({"id": root})).await;
    let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    h.ok(
        "task.update",
        json!({"id": root, "expectVersion": v, "patch": {"intent": "done"}}),
    )
    .await;
    settle().await;
    let got = h
        .store
        .query(|c| c.ask_get(ask["id"].as_str().unwrap()))
        .unwrap()
        .ask;
    assert_eq!(got.state, AskState::Dismissed);
}
