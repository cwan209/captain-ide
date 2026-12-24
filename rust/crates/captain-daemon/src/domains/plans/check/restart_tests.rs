use std::sync::Arc;

use serde_json::json;

use super::super::tests::{checker, notes, run_state, split, starts};
use super::*;
use crate::domain::{CallOptions, Domain as _};
use crate::testkit::{Harness, RunCall, settle};
use captain_core::{RunRole, RunState};

const FILE: &str = "home/plan-check-in-flight.json";

/// The next daemon's plan checks, on the same home and database.
async fn restarted(h: &Harness) -> Arc<PlanCheck> {
    let next = PlanCheck::new(
        Arc::clone(&h.rt),
        Arc::clone(&h.store),
        Arc::clone(&h.domains.worktrees),
        Arc::clone(&h.domains.reviews),
    );
    Arc::clone(&next).start().await.unwrap();
    for _ in 0..100 {
        settle().await;
        if next.lock().starting.is_empty() && !next.lock().by_run.is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    next
}

#[tokio::test]
async fn a_check_cut_off_by_a_restart_is_done_again() {
    let h = Harness::new(true).await;
    let (root, _) = split(&h).await;
    let leader = h.agent(RunRole::Leader, Some(&root));
    let params = json!({"id": root, "model": "sonnet"});
    h.call_as(&leader, "plan.check", params, CallOptions::default())
        .await
        .unwrap();
    let next = restarted(&h).await;
    let s = starts(&h);
    assert_eq!(s.len(), 2);
    assert_eq!(
        (s[1].model.as_str(), s[1].role),
        ("sonnet", RunRole::Verifier)
    );
    assert!(
        notes(&h, &root)
            .iter()
            .any(|n| n.contains("starting it again"))
    );
    // Its result reaches whoever asked, and then nothing is left to do again.
    let run = next.lock().by_run.keys().next().cloned().unwrap();
    next.checked(&run, "fine").unwrap();
    settle().await;
    let asked = leader.run.unwrap().id;
    assert!(h.runs.calls().iter().any(
        |c| matches!(c, RunCall::Send(to, t) if *to == asked && t.contains("plan check done"))
    ));
    assert!(!h.dir.path().join(FILE).exists());
}

#[tokio::test]
async fn a_finished_check_is_not_done_again() {
    let h = Harness::new(true).await;
    let (root, _) = split(&h).await;
    let out = h.ok("plan.check", json!({"id": root})).await;
    let run = out["runId"].as_str().unwrap().to_owned();
    assert!(h.dir.path().join(FILE).exists());
    h.call_as(
        &checker(&run, &root),
        "plan.checked",
        json!({"summary": "fine"}),
        CallOptions::default(),
    )
    .await
    .unwrap();
    settle().await;
    assert!(!h.dir.path().join(FILE).exists());
}

#[tokio::test]
async fn a_checker_that_ends_with_the_daemon_is_left_to_the_next_one() {
    let h = Harness::new(true).await;
    let (root, _) = split(&h).await;
    let out = h.ok("plan.check", json!({"id": root})).await;
    h.rt.shutdown.cancel();
    run_state(&h, out["runId"].as_str().unwrap(), RunState::Exited).await;
    assert_eq!(starts(&h).len(), 1);
    assert!(h.dir.path().join(FILE).exists());
}

#[tokio::test]
async fn a_check_cut_off_again_and_again_is_given_up_with_a_word() {
    let h = Harness::new(true).await;
    let (root, _) = split(&h).await;
    h.ok("plan.check", json!({"id": root})).await;
    for _ in 0..MAX_RUNS {
        restarted(&h).await;
    }
    settle().await;
    assert_eq!(starts(&h).len(), MAX_RUNS);
    assert!(
        notes(&h, &root)
            .iter()
            .any(|n| n.contains("only partly checked"))
    );
    assert!(!h.dir.path().join(FILE).exists());
}
