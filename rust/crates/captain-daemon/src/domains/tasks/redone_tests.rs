use std::time::Duration;

use captain_core::RunRole;
use serde_json::{Value, json};

use crate::testkit::{Harness, RunCall};

async fn task(h: &Harness, title: &str) -> String {
    h.ok(
        "task.create",
        json!({"title": title, "brief": "b", "acceptance": "- a"}),
    )
    .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn set(h: &Harness, id: &str, intent: &str) {
    h.rt.clock.advance(1000);
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    h.ok(
        "task.update",
        json!({"id": id, "expectVersion": v, "patch": {"intent": intent}}),
    )
    .await;
    h.rt.clock.advance(1000);
    tokio::time::sleep(Duration::from_millis(200)).await;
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

async fn pair(h: &Harness) -> (String, String) {
    let (a, b) = (task(h, "Export").await, task(h, "Import").await);
    let dep: Value = json!({"blockerId": a, "blockedId": b});
    h.ok("task.addDep", dep).await;
    (a, b)
}

#[tokio::test]
async fn an_agent_hears_that_what_it_builds_on_is_done_again() {
    let h = Harness::new(true).await;
    let (a, b) = pair(&h).await;
    set(&h, &a, "done").await;
    let run = h.agent(RunRole::Worker, Some(&b)).run.unwrap().id;
    let other = task(&h, "Other").await;
    let other = h.agent(RunRole::Worker, Some(&other)).run.unwrap().id;
    assert_eq!(told(&h, &run), Vec::<String>::new());

    set(&h, &a, "todo").await;
    let heard = told(&h, &run);
    assert_eq!(heard.len(), 1, "{heard:?}");
    assert!(heard[0].contains("\"Export\", which your task builds on, was opened again"));

    set(&h, &a, "done").await;
    let heard = told(&h, &run);
    assert_eq!(heard.len(), 2, "{heard:?}");
    assert!(heard[1].contains(&format!("git merge --no-edit captain/{a}")));
    assert_eq!(told(&h, &other), Vec::<String>::new());
}

#[tokio::test]
async fn work_already_handed_over_is_left_alone() {
    let h = Harness::new(true).await;
    let (a, b) = pair(&h).await;
    set(&h, &a, "done").await;
    let run = h.agent(RunRole::Worker, Some(&b)).run.unwrap().id;
    set(&h, &b, "verify").await;
    set(&h, &a, "todo").await;
    assert_eq!(told(&h, &run), Vec::<String>::new());
}

#[tokio::test]
async fn an_agent_in_a_group_hears_of_what_the_group_waited_for() {
    let h = Harness::new(true).await;
    let (a, group) = pair(&h).await;
    let sub = h
        .ok(
            "task.create",
            json!({"title": "Sub", "brief": "b", "acceptance": "- a", "parentId": group}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    set(&h, &a, "done").await;
    let run = h.agent(RunRole::Worker, Some(&sub)).run.unwrap().id;
    set(&h, &a, "todo").await;
    let heard = told(&h, &run);
    assert_eq!(heard.len(), 1, "{heard:?}");
    set(&h, &a, "done").await;
    assert_eq!(told(&h, &run).len(), 2);
}
