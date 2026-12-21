use std::collections::HashMap;

use super::*;
use crate::caller::{Caller, CallerRun};
use crate::domain::CallOptions;
use crate::run_control::RunChanged;
use crate::testkit::{Harness, RunCall, settle};
use captain_core::{Run, RunPurpose, RunRole, RunState};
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

fn checker(run_id: &str, task: &str) -> Caller {
    Caller {
        token: None,
        actor: format!("run:{run_id}"),
        kind: captain_protocol::Role::Verifier,
        run: Some(CallerRun {
            id: run_id.to_owned(),
            role: captain_protocol::Role::Verifier,
            task_id: Some(task.to_owned()),
            trial_id: None,
        }),
    }
}

#[tokio::test]
async fn a_shadow_check_shows_the_numbers_labels_its_findings_and_tells_nobody() {
    let h = Harness::new(true).await;
    let root = create(&h, "root", None).await;
    let a = create(&h, "a", Some(&root)).await;
    let b = create(&h, "b", Some(&root)).await;
    let input = ReshapeInput {
        reasons: vec!["Subtask a finished.".into()],
        signals: HashMap::from([(a.clone(), "state done · worker cost $9.00".into())]),
    };
    let started = h
        .domains
        .check
        .check_as(&root, Some("sonnet".into()), "system", Some(&input))
        .await
        .unwrap();
    let req = h
        .runs
        .calls()
        .into_iter()
        .find_map(|c| match c {
            RunCall::Start(r) => Some(r),
            _ => None,
        })
        .unwrap();
    assert_eq!(req.role, RunRole::Verifier);
    assert_eq!(req.purpose, Some(RunPurpose::PlanCheck));
    assert_eq!(req.model, "sonnet");
    assert!(req.brief.starts_with("# Reshape check: root"));
    assert!(req.brief.contains("## Why now\n\n- Subtask a finished."));
    assert!(req.brief.contains("So far: state done · worker cost $9.00"));
    assert!(req.brief.contains("So far: nothing recorded"));
    assert!(req.brief.contains("DROP (granularity)"));

    let me = checker(&started.run_id, &root);
    let body = json!({"taskId": b, "kind": "granularity", "body": "DROP: a did it"});
    h.call_as(&me, "plan.finding", body, CallOptions::default())
        .await
        .unwrap();
    let threads = h.ok("comment.list", json!({"rootId": root})).await;
    assert_eq!(threads["threads"][0]["label"], "reshape:granularity");
    h.call_as(
        &me,
        "plan.checked",
        json!({"summary": "drop b"}),
        CallOptions::default(),
    )
    .await
    .unwrap();
    let run = h.store.query(|c| c.run_get(&started.run_id)).unwrap().run;
    h.rt.bus.emit(&RunChanged(Run {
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
    let notes = h
        .store
        .query(|c| {
            c.task_history(&captain_core::domains::tasks::HistoryParams {
                id: root.clone(),
                limit: Some(100),
                cursor: None,
            })
        })
        .unwrap();
    let texts: Vec<&str> = notes.items.iter().map(|i| i.text.as_str()).collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains("reshape check started (sonnet"))
    );
    assert!(
        texts
            .iter()
            .any(|t| t.contains("reshape check done: 1 finding. drop b"))
    );
}
