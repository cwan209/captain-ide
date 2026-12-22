use std::sync::Arc;

use captain_core::{AskKind, CreateAskParams, RunRole};
use serde_json::json;

use super::super::tests::{record, task, until};
use super::*;
use crate::caller::Caller;
use crate::domain::{CallOptions, Domain as _};
use crate::testkit::{Harness, RunCall, settle};

/// A task in verify that no check knows about, as an agent's handover leaves it when the daemon
/// stops at once.
async fn handed_over(h: &Harness, id: &str, who: Option<&Caller>) {
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    let p = json!({"id": id, "expectVersion": v, "patch": {"intent": "verify"}});
    match who {
        Some(agent) => {
            let opts = CallOptions::default();
            h.call_as(agent, "task.update", p, opts).await.unwrap();
        }
        None => {
            h.ok("task.update", p).await;
        }
    }
    settle().await;
}

fn verifiers(h: &Harness) -> usize {
    let calls = h.runs.calls();
    let of = |c: &RunCall| matches!(c, RunCall::Start(r) if r.role == RunRole::Verifier);
    calls.iter().filter(|c| of(c)).count()
}

async fn restarted(h: &Harness) {
    Arc::clone(&h.domains.verify).start().await.unwrap();
    until(|| verifiers(h) > 0).await;
}

#[tokio::test]
async fn a_handover_the_last_daemon_never_got_to_is_verified_after_a_restart() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let (id, persons) = (task(&h).await, task(&h).await);
    let worker = h.agent(RunRole::Worker, Some(&id));
    Arc::clone(&h.domains.verify).stop().await;
    handed_over(&h, &id, Some(&worker)).await;
    // The person may be about to judge it themselves.
    handed_over(&h, &persons, None).await;
    assert_eq!(verifiers(&h), 0);

    let missed = h.domains.verify.missed_handovers(&HashMap::new());
    assert!(matches!(&missed[..], [Seen::HandedOver(t, _)] if *t == id));
    restarted(&h).await;
    assert_eq!(verifiers(&h), 1);
}

#[tokio::test]
async fn one_that_was_judged_or_asked_about_is_left_alone() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let (judged, asked) = (task(&h).await, task(&h).await);
    for id in [&judged, &asked] {
        let worker = h.agent(RunRole::Worker, Some(id));
        handed_over(&h, id, Some(&worker)).await;
    }
    until(|| verifiers(&h) == 2).await;
    let of = |id: &str| {
        let runs = h.store.query(captain_core::Core::runs_active).unwrap();
        let mut runs = runs.into_iter().map(|r| r.run);
        runs.find(|r| r.role == RunRole::Verifier && r.task_id.as_deref() == Some(id))
            .unwrap()
            .id
    };
    let fail = json!({"result": "fail", "passed": 0, "total": 1, "summary": "no"});
    record(&h, &of(&judged), &judged, fail).await;
    let p = CreateAskParams {
        kind: Some(AskKind::Stuck),
        route_to: Some("user".into()),
        task_id: Some(asked.clone()),
        body: "stuck".into(),
        ..CreateAskParams::default()
    };
    h.store
        .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        .unwrap();
    let missed = h.domains.verify.missed_handovers(&HashMap::new());
    assert!(missed.is_empty(), "{missed:?}");
}
