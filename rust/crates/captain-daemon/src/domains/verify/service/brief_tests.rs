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

/// Luke 12/25: a website passed every check of its features and was plain.
#[tokio::test]
async fn the_look_of_pages_with_a_mockup_is_judged_from_screenshots() {
    const RULE: &str = "visibly plainer than the mockup";
    let h = Harness::new(true).await;
    for mockup in [false, true] {
        let new =
            json!({"title": "t", "brief": "b", "acceptance": "1. it works", "phase": "draft"});
        let id = h.ok("task.create", new).await["task"]["id"].clone();
        if mockup {
            let p = json!({"id": id, "expectVersion": 0, "html": "<html>home",
                "pages": [{"title": "Home", "at": "#home"}]});
            h.ok("plan.setMockup", p).await;
        }
        let version = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
        h.ok("plan.approve", json!({"id": id, "expectVersion": version}))
            .await;
        h.domains
            .worktrees
            .ensure(id.as_str().unwrap())
            .await
            .unwrap();
        h.ok("task.verify", json!({"id": id})).await;
        let brief = started(&h).pop().unwrap().brief;
        assert_eq!(brief.contains(RULE), mockup, "{brief}");
    }
}
