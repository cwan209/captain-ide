use std::time::Duration;

use captain_core::RunRole;
use serde_json::{Value, json};

use crate::testkit::{Harness, RunCall};

fn told(h: &Harness, run: &str) -> Vec<String> {
    let sent = h.runs.calls().into_iter().filter_map(|c| match c {
        RunCall::Send(to, t) if to == run => Some(t),
        _ => None,
    });
    sent.collect()
}

async fn task(h: &Harness, title: &str, parent: Option<&str>) -> String {
    let mut p = json!({"title": title, "brief": "b", "acceptance": "- a", "phase": "draft"});
    if let Some(parent) = parent {
        p["parentId"] = parent.into();
    }
    let made = h.ok("task.create", p).await;
    made["task"]["id"].as_str().unwrap().to_owned()
}

async fn decide(h: &Harness, id: &str, choices: &[&str]) {
    let all: Vec<Value> = (choices.iter())
        .map(|c| json!({"choice": c, "why": "w"}))
        .collect();
    let plan = h.ok("plan.get", json!({"id": id})).await;
    let version = plan["plan"]["version"].as_i64().unwrap_or(0);
    let p = json!({"id": id, "expectVersion": version, "parts": {"goal": "g", "decisions": all}});
    h.ok("plan.setParts", p).await;
}

async fn wait() {
    tokio::time::sleep(Duration::from_millis(400)).await;
}

#[tokio::test]
async fn agents_at_work_hear_of_a_decision_that_changed() {
    let h = Harness::with_vars(&[("CAPTAIN_TEST_COMMENT_BATCH_MS", "100")]).await;
    let root = task(&h, "Booking", None).await;
    let list = task(&h, "List", Some(&root)).await;
    let form = task(&h, "Form", Some(&root)).await;
    decide(&h, &root, &["Until 23:00", "Blue"]).await;
    let version = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    let p = json!({"id": root, "expectVersion": version});
    h.ok("plan.approve", p).await;
    h.rt.clock.advance(1000);
    let leader = h.agent(RunRole::Leader, Some(&root)).run.unwrap().id;
    let worker = h.agent(RunRole::Worker, Some(&list)).run.unwrap().id;
    // Right after the approval: what the plan was approved with is no news.
    h.rt.clock.advance(1000);
    let seq = h.store.query(captain_core::Core::last_seq).unwrap();
    decide(&h, &root, &["Until 18:00", "Blue"]).await;
    h.rt.clock.advance(1000);
    let later = h.agent(RunRole::Worker, Some(&form)).run.unwrap().id;
    wait().await;
    for run in [&leader, &worker] {
        let heard = told(&h, run);
        assert_eq!(heard.len(), 1, "{heard:?}");
        assert!(heard[0].contains("No longer:\n- Until 23:00\n\nNow:\n- Until 18:00\n"));
        assert!(!heard[0].contains("Blue"));
    }
    assert!(told(&h, &later).is_empty(), "it read the new one");
    // A check that began before is of the old decision.
    let stale = |id: &str| {
        let q = h
            .store
            .query(|c| crate::domains::verify::reworded_since(c, id, seq));
        q.unwrap()
    };
    assert!(stale(&list) && stale(&root));

    // The same decisions with another reason are no news.
    decide(&h, &root, &["Until 18:00", "Blue"]).await;
    wait().await;
    assert_eq!(told(&h, &worker).len(), 1);
}
