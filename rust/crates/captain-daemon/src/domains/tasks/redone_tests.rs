use std::time::Duration;

use captain_core::RunRole;
use serde_json::{Value, json};

use crate::testkit::{Harness, RunCall, init_repo};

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

/// What `run` was told, once that is `n` messages: a busy machine takes longer than `set` sleeps.
async fn hears(h: &Harness, run: &str, n: usize) -> Vec<String> {
    for _ in 0..600 {
        if told(h, run).len() >= n {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let all = told(h, run);
    assert_eq!(all.len(), n, "{all:?}");
    all
}

/// What each of `runs` was told last, after `id` was opened again and finished.
async fn reopened_and_done(h: &Harness, id: &str, runs: &[String; 2]) -> [String; 2] {
    for (n, intent) in [(1, "todo"), (2, "done")] {
        set(h, id, intent).await;
        for run in runs {
            hears(h, run, n).await;
        }
    }
    runs.clone().map(|r| told(h, &r).pop().unwrap())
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
    let heard = hears(&h, &run, 1).await;
    assert!(heard[0].contains("\"Export\", which your task builds on, was opened again"));

    set(&h, &a, "done").await;
    let heard = hears(&h, &run, 2).await;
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
    hears(&h, &run, 1).await;
    set(&h, &a, "done").await;
    hears(&h, &run, 2).await;
}

/// A tree without a repository has no branches: its agents share one folder.
#[tokio::test]
async fn in_a_plain_folder_nobody_is_told_to_merge() {
    let h = Harness::new(true).await;
    let new = |title: &str, parent: Option<&str>| {
        let mut v = json!({"title": title, "brief": "b", "acceptance": "- a"});
        match parent {
            Some(p) => v["parentId"] = json!(p),
            None => v["noRepo"] = json!(true),
        }
        v
    };
    let id = |v: Value| v["task"]["id"].as_str().unwrap().to_owned();
    let root = id(h.ok("task.create", new("Trip", None)).await);
    let a = id(h
        .ok("task.create", new("Hotels", Some(root.as_str())))
        .await);
    let b = id(h
        .ok("task.create", new("Budget", Some(root.as_str())))
        .await);
    let other = id(h.ok("task.create", new("Packing", None)).await);
    for blocked in [&b, &other] {
        let dep = json!({"blockerId": a, "blockedId": blocked});
        h.ok("task.addDep", dep).await;
    }
    set(&h, &a, "done").await;
    let runs = [&b, &other].map(|t| h.agent(RunRole::Worker, Some(t)).run.unwrap().id);
    let heard = reopened_and_done(&h, &a, &runs).await;
    assert!(heard[0].contains("in the folder you work in"), "{heard:?}");
    assert!(
        heard[1].contains("capi artifact list --task-id t_"),
        "{heard:?}"
    );
    assert!(!heard.concat().contains("git merge"), "{heard:?}");
}

/// Named by its path in one tree and by nothing in the other, it was taken for two repositories.
#[tokio::test]
async fn one_repository_by_two_names_is_one_place() {
    let h = Harness::new(true).await;
    let (a, b) = pair(&h).await;
    let other = h.ws.join("other");
    init_repo(&other);
    let set_repo = async |id: &str, repo: &std::path::Path| {
        let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
        let patch = json!({"id": id, "expectVersion": v, "patch": {"repo": repo}});
        h.ok("task.update", patch).await;
    };
    let docs = task(&h, "Docs").await;
    h.ok("task.addDep", json!({"blockerId": a, "blockedId": docs}))
        .await;
    set_repo(&a, &h.ws).await;
    set_repo(&docs, &other).await;
    set(&h, &a, "done").await;
    let runs = [&b, &docs].map(|t| h.agent(RunRole::Worker, Some(t)).run.unwrap().id);
    let [same, elsewhere] = reopened_and_done(&h, &a, &runs).await;
    assert!(same.contains("git merge --no-edit captain/"), "{same}");
    assert!(!elsewhere.contains("git merge"), "{elsewhere}");
}

/// It began on the first part of the other's work and would wait for the rest for good.
#[tokio::test]
async fn an_agent_hears_that_what_it_builds_on_was_cancelled() {
    let h = Harness::new(true).await;
    let (a, b) = pair(&h).await;
    let run = h.agent(RunRole::Worker, Some(&b)).run.unwrap().id;
    set(&h, &a, "cancelled").await;
    let heard = hears(&h, &run, 1).await;
    assert!(
        heard[0].contains("\"Export\", which your task builds on, was cancelled"),
        "{heard:?}"
    );
}
