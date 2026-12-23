use std::time::Duration;

use captain_core::RunRole;
use serde_json::{Value, json};

use crate::testkit::{Harness, RunCall};

async fn harness() -> Harness {
    Harness::with_vars(&[("CAPTAIN_TEST_COMMENT_BATCH_MS", "100")]).await
}

fn told(h: &Harness, run: &str) -> Vec<String> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Send(to, t) if to == run => Some(t),
            _ => None,
        })
        .collect()
}

async fn task(h: &Harness) -> String {
    h.ok(
        "task.create",
        json!({"title": "Export", "brief": "b", "acceptance": "- a"}),
    )
    .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn change(h: &Harness, id: &str, patch: Value) {
    h.rt.clock.advance(1000);
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    h.ok(
        "task.update",
        json!({"id": id, "expectVersion": v, "patch": patch}),
    )
    .await;
}

async fn wait() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

#[tokio::test]
async fn a_worker_hears_once_that_its_done_when_changed() {
    let h = harness().await;
    let id = task(&h).await;
    let run = h.agent(RunRole::Worker, Some(&id)).run.unwrap().id;
    change(&h, &id, json!({"acceptance": "- a\n- b"})).await;
    change(&h, &id, json!({"acceptance": "- a\n- b\n- c"})).await;
    wait().await;
    let heard = told(&h, &run);
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!(heard[0].contains("The done-when lines of your task"));
    change(&h, &id, json!({"model": "haiku", "title": "Export 2"})).await;
    wait().await;
    assert_eq!(told(&h, &run).len(), 1);
}

#[tokio::test]
async fn a_worker_is_not_told_of_its_own_change_or_of_one_before_it_started() {
    let h = harness().await;
    let id = task(&h).await;
    change(&h, &id, json!({"brief": "new"})).await;
    h.rt.clock.advance(1000);
    let w = h.agent(RunRole::Worker, Some(&id));
    let run = w.run.as_ref().unwrap().id.clone();
    h.rt.clock.advance(1000);
    h.store
        .command_as(&w.actor, |c, ctx| {
            let version = c.task_get(&id)?.task.task.version;
            let p = serde_json::from_value(
                json!({"id": id, "expectVersion": version, "patch": {"brief": "mine"}}),
            )
            .unwrap();
            c.task_update(ctx, &p)
        })
        .unwrap();
    wait().await;
    assert_eq!(told(&h, &run), Vec::<String>::new());
}

#[tokio::test]
async fn a_leader_hears_that_the_goal_of_its_tree_changed() {
    let h = harness().await;
    let id = task(&h).await;
    let child = h
        .ok("task.create", json!({"title": "Part", "parentId": id}))
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let leader = h.agent(RunRole::Leader, Some(&id)).run.unwrap().id;
    let worker = h.agent(RunRole::Worker, Some(&child)).run.unwrap().id;
    change(&h, &id, json!({"brief": "CSV, not JSON"})).await;
    wait().await;
    let heard = told(&h, &leader);
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!(heard[0].contains("compare its subtasks with the new text"));
    assert_eq!(told(&h, &worker), Vec::<String>::new());
}

#[tokio::test]
async fn a_leader_leaves_its_plan_alone_while_the_person_reads_it() {
    let h = harness().await;
    // Not `task`: a review of a plan that is no draft is closed as answered.
    let id = h
        .ok(
            "task.create",
            json!({"title": "Export", "brief": "b", "acceptance": "- a", "phase": "draft"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let leader = h.agent(RunRole::Leader, Some(&id)).run.unwrap().id;
    let review = captain_core::CreateAskParams {
        task_id: Some(id.clone()),
        body: "plan".into(),
        kind: Some(captain_core::AskKind::PlanReview),
        route_to: Some("user".into()),
        ..Default::default()
    };
    h.store
        .command_as("system", |c, ctx| c.ask_create(ctx, &review))
        .unwrap();
    change(&h, &id, json!({"brief": "CSV, not JSON"})).await;
    wait().await;
    let heard = told(&h, &leader);
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!(heard[0].contains("leave the plan as it is until they answer"));
}

#[tokio::test]
async fn a_leader_hears_that_a_group_in_its_tree_changed_but_not_a_waiting_subtask() {
    let h = harness().await;
    let id = task(&h).await;
    let mut under = Vec::new();
    for title in ["Group", "Part"] {
        let parent = under.last().unwrap_or(&id).clone();
        let made = h
            .ok("task.create", json!({"title": title, "parentId": parent}))
            .await;
        under.push(made["task"]["id"].as_str().unwrap().to_owned());
    }
    let leader = h.agent(RunRole::Leader, Some(&id)).run.unwrap().id;
    // Its worker is not at it yet: it reads the new text when it starts.
    change(&h, &under[1], json!({"brief": "CSV, not JSON"})).await;
    wait().await;
    assert_eq!(told(&h, &leader), Vec::<String>::new());
    change(&h, &under[0], json!({"brief": "CSV, not JSON"})).await;
    wait().await;
    let heard = told(&h, &leader);
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!(heard[0].contains("The brief of the task in your tree"));
}
