use serde_json::json;

use super::super::tests::{started, task};
use crate::testkit::Harness;

/// Luke 12/24: a small change was checked for over 20 minutes and then failed for what the
/// verifier's own surroundings lacked.
#[tokio::test]
async fn a_verifier_runs_little_and_blames_the_work_for_nothing_else() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    h.domains.worktrees.ensure(&id).await.unwrap();
    h.ok("task.verify", json!({"id": id})).await;
    let brief = started(&h).pop().unwrap().brief;
    for told in [
        "by name and never a whole suite, on a copy of",
        "never stop, remove or prune a container",
        "never measure the old code again",
        "in square brackets: `[2] Run the unit tests`",
        "\"could not be checked here\"",
    ] {
        assert!(brief.contains(told), "{told}\n{brief}");
    }
    assert_eq!(
        brief.contains("there is no `timeout` command"),
        cfg!(target_os = "macos")
    );
}

/// Real Claude, 12/24: work passed 8 of 8 that broke a promise of the plan the person approved.
#[tokio::test]
async fn work_that_goes_against_the_approved_plan_does_not_pass() {
    const RULE: &str = "Decision 1: In which order? → As they happened";
    let h = Harness::new(true).await;
    let plain = task(&h).await;
    h.domains.worktrees.ensure(&plain).await.unwrap();
    h.ok("task.verify", json!({"id": plain})).await;
    assert!(!started(&h).pop().unwrap().brief.contains(RULE));

    let id = task(&h).await;
    h.ok(
        "plan.setParts",
        json!({"id": id, "expectVersion": 0, "parts": {"goal": "g", "decisions": [
            {"question": "In which order?", "choice": "As they happened", "why": "w"}
        ]}}),
    )
    .await;
    h.domains.worktrees.ensure(&id).await.unwrap();
    h.ok("task.verify", json!({"id": id})).await;
    let brief = started(&h).pop().unwrap().brief;
    assert!(brief.contains(RULE), "{brief}");
    assert!(brief.contains("- In which order? → As they happened"));
}
