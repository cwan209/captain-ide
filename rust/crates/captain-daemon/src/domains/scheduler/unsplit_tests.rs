use std::sync::Arc;
use std::time::Duration;

use serde_json::json;

use super::super::{Scheduler, SchedulerConfig};
use super::*;
use crate::testkit::{Harness, RunCall, settle};

/// A draft with a brief, planned by a leader that is between turns; returns the task and the leader.
async fn planned(h: &Harness) -> (String, String) {
    let task = new_task(h, json!({"title": "Typo", "phase": "draft"})).await;
    let leader = h.agent(RunRole::Leader, Some(&task)).run.unwrap().id;
    let set = captain_core::domains::tasks::SetLeaderParams {
        id: task.clone(),
        run_id: leader.clone(),
    };
    h.store
        .command_as("system", |c, ctx| c.task_set_leader(ctx, &set))
        .unwrap();
    moved(h, &leader, "working");
    moved(h, &leader, "idle");
    (task, leader)
}

async fn new_task(h: &Harness, mut p: serde_json::Value) -> String {
    p["brief"] = json!("b");
    p["acceptance"] = json!("a");
    h.ok("task.create", p).await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn moved(h: &Harness, run: &str, to: &str) {
    let p: captain_core::domains::runs::TransitionParams =
        serde_json::from_value(json!({"id": run, "to": to, "confidence": "certain"})).unwrap();
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap();
}

async fn approve(h: &Harness, task: &str) {
    let v = h.ok("task.get", json!({"id": task})).await["task"]["version"].clone();
    h.ok("plan.approve", json!({"id": task, "expectVersion": v}))
        .await;
    settle().await;
}

fn scheduler(h: &Harness) -> Arc<Scheduler> {
    Scheduler::new(
        Arc::clone(&h.rt),
        Arc::clone(&h.store),
        Arc::new(Leaders::new(Arc::clone(&h.rt), Arc::clone(&h.store), None)),
        None,
        SchedulerConfig {
            enabled: true,
            max_workers: 3,
            settle: Duration::from_millis(10),
        },
    )
}

/// Role and task of every run started.
fn starts(h: &Harness) -> Vec<(RunRole, String)> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Start(r) => Some((r.role, r.task_id.unwrap_or_default())),
            _ => None,
        })
        .collect()
}

fn stops(h: &Harness, run: &str) -> bool {
    h.runs.calls().contains(&RunCall::Stop(run.to_owned()))
}

#[tokio::test]
async fn an_approved_plan_without_subtasks_ends_its_leader_and_starts_one_worker() {
    let h = Harness::new(true).await;
    let (task, leader) = planned(&h).await;
    let s = scheduler(&h);
    s.pass().await;
    assert!(!stops(&h, &leader), "still planning a draft");

    approve(&h, &task).await;
    s.pass().await;
    assert!(stops(&h, &leader));
    // The fake only records the stop; the worker waits until the leader is gone.
    assert_eq!(starts(&h), vec![]);
    moved(&h, &leader, "exited");
    s.pass().await;
    assert_eq!(starts(&h), vec![(RunRole::Worker, task.clone())]);

    // Once: a worker that ended waits for a person, as everywhere else.
    let worker = h.store.query(Core::runs_active).unwrap()[0].run.id.clone();
    moved(&h, &worker, "exited");
    s.pass().await;
    assert_eq!(starts(&h).len(), 1);
}

#[tokio::test]
async fn a_leader_still_in_its_turn_ends_it_first() {
    let h = Harness::new(true).await;
    let (task, leader) = planned(&h).await;
    moved(&h, &leader, "working");
    approve(&h, &task).await;
    let s = scheduler(&h);
    s.pass().await;
    assert!(!stops(&h, &leader));
    moved(&h, &leader, "idle");
    s.pass().await;
    assert!(stops(&h, &leader));
}

#[tokio::test]
async fn the_approval_settles_the_leaders_open_questions() {
    let h = Harness::new(true).await;
    let (task, leader) = planned(&h).await;
    for (author, body) in [
        (format!("run:{leader}"), "One PR?"),
        ("user".into(), "Mine"),
    ] {
        let p = captain_core::CreateAskParams {
            body: body.into(),
            task_id: Some(task.clone()),
            run_id: author.starts_with("run:").then(|| leader.clone()),
            kind: Some(AskKind::Question),
            route_to: Some("user".into()),
            ..captain_core::CreateAskParams::default()
        };
        h.store
            .command_as(&author, |c, ctx| c.ask_create(ctx, &p))
            .unwrap();
    }
    approve(&h, &task).await;
    scheduler(&h).pass().await;
    let open = h
        .store
        .query(|c| {
            c.ask_list(&AskListParams {
                task_id: Some(task.clone()),
                state: Some(AskState::Open),
                ..AskListParams::default()
            })
        })
        .unwrap()
        .items;
    let left: Vec<&str> = open.iter().map(|a| a.body.as_str()).collect();
    assert_eq!(left, ["Mine"]);
}

/// The leader wrote one subtask, found the task small enough and cancelled it: approved, the task went
/// to its check with nothing done (real Claude, 12/26).
#[tokio::test]
async fn a_subtask_given_up_while_planning_leaves_the_task_to_one_worker() {
    let h = Harness::new(true).await;
    let (task, leader) = planned(&h).await;
    let kid = new_task(
        &h,
        json!({"title": "Part", "parentId": task, "phase": "draft"}),
    )
    .await;
    let v = h.ok("task.get", json!({"id": kid})).await["task"]["version"].clone();
    let p = json!({"id": kid, "expectVersion": v, "patch": {"intent": "cancelled"}});
    h.ok("task.update", p).await;
    approve(&h, &task).await;
    let s = scheduler(&h);
    s.pass().await;
    moved(&h, &leader, "exited");
    s.pass().await;
    assert_eq!(starts(&h), vec![(RunRole::Worker, task.clone())]);
    let intent = h.ok("task.get", json!({"id": task})).await["task"]["intent"].clone();
    assert_eq!(intent, "todo");
    let kid = h.ok("task.get", json!({"id": kid})).await;
    assert!(kid["task"]["archivedAt"].is_string(), "{kid}");
}

/// Its work was planned as subtasks, so no worker takes the whole task.
#[tokio::test]
async fn a_tree_that_lost_its_subtasks_is_left_to_its_leader() {
    let h = Harness::new(true).await;
    let (task, leader) = planned(&h).await;
    let kid = new_task(
        &h,
        json!({"title": "Part", "parentId": task, "phase": "draft"}),
    )
    .await;
    approve(&h, &task).await;
    let v = h.ok("task.get", json!({"id": kid})).await["task"]["version"].clone();
    h.ok("task.archive", json!({"id": kid, "expectVersion": v}))
        .await;
    let s = scheduler(&h);
    s.pass().await;
    assert!(!stops(&h, &leader));
    moved(&h, &leader, "exited");
    s.pass().await;
    assert_eq!(starts(&h), vec![]);
}

#[tokio::test]
async fn subtasks_added_after_the_planning_leader_ended_get_a_leader() {
    let h = Harness::new(true).await;
    let (task, leader) = planned(&h).await;
    approve(&h, &task).await;
    moved(&h, &leader, "exited");
    let s = scheduler(&h);
    s.pass().await;
    h.rt.clock.advance(1000);
    let kid = new_task(
        &h,
        json!({"title": "Part", "parentId": task, "phase": "approved"}),
    )
    .await;
    s.pass().await;
    s.pass().await;
    assert_eq!(
        starts(&h),
        vec![
            (RunRole::Worker, task.clone()),
            (RunRole::Leader, task),
            (RunRole::Worker, kid)
        ]
    );
}

/// Cancelling or pausing it ended the leader, setting it to done did not (exploratory test 12/23).
#[tokio::test]
async fn a_task_without_subtasks_set_to_done_ends_its_leader() {
    let h = Harness::new(true).await;
    let (task, leader) = planned(&h).await;
    let s = scheduler(&h);
    s.pass().await;
    assert!(!stops(&h, &leader), "it is still planning");
    set_done(&h, &task).await;
    s.pass().await;
    assert!(stops(&h, &leader));
}

async fn set_done(h: &Harness, task: &str) {
    let v = h.ok("task.get", json!({"id": task})).await["task"]["version"].clone();
    h.ok(
        "task.update",
        json!({"id": task, "expectVersion": v, "patch": {"intent": "done"}}),
    )
    .await;
}

#[tokio::test]
async fn a_tree_moved_under_another_ends_its_leader_once_done() {
    let h = Harness::new(true).await;
    let (task, leader) = planned(&h).await;
    let top = new_task(&h, json!({"title": "Top", "phase": "draft"})).await;
    let v = h.ok("task.get", json!({"id": task})).await["task"]["version"].clone();
    h.ok(
        "task.move",
        json!({"id": task, "expectVersion": v, "newParentId": top}),
    )
    .await;
    let s = scheduler(&h);
    s.pass().await;
    assert!(!stops(&h, &leader));
    set_done(&h, &task).await;
    s.pass().await;
    assert!(stops(&h, &leader));
}

/// Its leader merged the only subtask back into the draft and cancelled it: a verifier was started
/// for work nobody had begun (Mac mini, 12/25).
#[tokio::test]
async fn a_draft_whose_only_subtask_is_cancelled_is_not_handed_over() {
    let h = Harness::new(true).await;
    let (task, leader) = planned(&h).await;
    let part = new_task(
        &h,
        json!({"title": "Part", "phase": "draft", "parentId": task}),
    )
    .await;
    let s = scheduler(&h);
    s.pass().await;
    let v = h.ok("task.get", json!({"id": part})).await["task"]["version"].clone();
    h.ok(
        "task.update",
        json!({"id": part, "expectVersion": v, "patch": {"intent": "cancelled"}}),
    )
    .await;
    settle().await;
    s.pass().await;
    let told: Vec<_> = h
        .runs
        .calls()
        .into_iter()
        .filter(|c| format!("{c:?}").contains("Every subtask is done or cancelled"))
        .collect();
    assert!(told.is_empty(), "{told:?}");
    assert!(!stops(&h, &leader));
}
