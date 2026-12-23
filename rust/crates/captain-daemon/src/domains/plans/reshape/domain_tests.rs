use super::*;
use crate::caller::{Caller, CallerRun};
use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, settle};
use captain_core::{Run, RunPurpose, RunState};
use serde_json::json;

async fn create(h: &Harness, title: &str, parent: Option<&str>) -> String {
    let mut p =
        json!({"title": title, "brief": format!("do {title}"), "acceptance": "1. it works"});
    if let Some(parent) = parent {
        p["parentId"] = json!(parent);
    }
    h.ok("task.create", p).await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn set_intent(h: &Harness, id: &str, intent: &str) {
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    h.ok(
        "task.update",
        json!({"id": id, "expectVersion": v, "patch": {"intent": intent}}),
    )
    .await;
}

/// A running tree: root approved, three subtasks.
async fn tree(h: &Harness) -> (String, Vec<String>) {
    let root = create(h, "root", None).await;
    let mut kids = Vec::new();
    for t in ["a", "b", "c"] {
        kids.push(create(h, t, Some(&root)).await);
    }
    let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
        .await;
    (root, kids)
}

fn starts(h: &Harness) -> Vec<crate::run_control::StartRunRequest> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Start(r) => Some(r),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_finished_subtask_starts_a_shadow_check_that_tells_nobody() {
    let h = Harness::new(true).await;
    let settings = Settings {
        enabled: true,
        model: Some("sonnet".into()),
        gap_ms: 0,
    };
    let reshape = Reshape::new(
        Arc::clone(&h.rt),
        Arc::clone(&h.store),
        Arc::clone(&h.domains.check),
        settings,
    );
    Arc::clone(&reshape).start().await.unwrap();
    let (root, kids) = tree(&h).await;
    assert!(starts(&h).is_empty(), "approving is no reason");
    set_intent(&h, &kids[0], "done").await;
    for _ in 0..600 {
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        if !starts(&h).is_empty() {
            break;
        }
    }
    let req = starts(&h).pop().expect("a reshape check started");
    assert_eq!(req.role, RunRole::Verifier);
    assert_eq!(req.purpose, Some(RunPurpose::PlanCheck));
    assert_eq!(req.model, "sonnet");
    assert!(req.brief.starts_with("# Reshape check: root"));
    assert!(req.brief.contains("\"a\" finished."));
    assert!(req.brief.contains("So far: state done"));
    assert!(req.brief.contains("~$4.00 budget (unsized)"));

    let run_id = h
        .store
        .query(|c| c.run_list(&captain_core::domains::runs::RunListParams::default()))
        .unwrap()
        .items
        .into_iter()
        .find(|r| r.role == RunRole::Verifier)
        .unwrap()
        .id;
    let me = Caller {
        token: None,
        actor: format!("run:{run_id}"),
        kind: captain_protocol::Role::Verifier,
        run: Some(CallerRun {
            id: run_id.clone(),
            role: captain_protocol::Role::Verifier,
            task_id: Some(root.clone()),
            trial_id: None,
        }),
    };
    let body = json!({"taskId": kids[2], "kind": "granularity", "body": "DROP: a did it"});
    h.call_as(&me, "plan.finding", body, CallOptions::default())
        .await
        .unwrap();
    let threads = h.ok("comment.list", json!({"rootId": root})).await;
    assert_eq!(threads["threads"][0]["label"], "reshape:granularity");
    h.call_as(
        &me,
        "plan.checked",
        json!({"summary": "drop c"}),
        CallOptions::default(),
    )
    .await
    .unwrap();
    let run = h.store.query(|c| c.run_get(&run_id)).unwrap().run;
    h.rt.bus.emit(&crate::run_control::RunChanged(Run {
        state: RunState::Idle,
        ..run
    }));
    settle().await;
    assert!(
        !h.runs.calls().iter().any(|c| matches!(
            c,
            RunCall::Notify(_) | RunCall::Send(..) | RunCall::Relay(_)
        )),
        "shadow mode tells nobody"
    );
    let history = h
        .store
        .query(|c| {
            c.task_history(&captain_core::domains::tasks::HistoryParams {
                id: root.clone(),
                limit: Some(100),
                cursor: None,
            })
        })
        .unwrap();
    assert!(
        history
            .items
            .iter()
            .any(|i| i.text.contains("reshape check done: 1 finding. drop c"))
    );
}
