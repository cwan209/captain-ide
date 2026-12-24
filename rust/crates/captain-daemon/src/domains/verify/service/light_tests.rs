use serde_json::json;

use crate::domains::verify::service::tests::{config, started};
use crate::testkit::{Harness, commit_file};

/// What a check of a task with `effort` starts, after its worker committed a file or not. The
/// person's own check always fails, so no verifier starts where it ran.
async fn check(effort: Option<&str>, commits: bool) -> Option<crate::run_control::StartRunRequest> {
    let h = Harness::new(true).await;
    config(&h, &json!({"verify": {"commands": ["exit 3"]}}));
    let mut p = json!({"title": "t", "brief": "approve it", "acceptance": "1. it is approved"});
    if let Some(e) = effort {
        p["effort"] = json!(e);
    }
    let id = h.ok("task.create", p).await["task"]["id"].clone();
    let at = h.domains.worktrees.ensure(id.as_str().unwrap()).await;
    if commits {
        commit_file(at.unwrap().path.as_ref(), "a.txt", "a\n");
    }
    h.ok("task.verify", json!({"id": id})).await;
    started(&h).pop()
}

/// Luke 12/24: a task that only approves a PR ran the repository's whole test suite for its check.
#[tokio::test]
async fn a_light_task_that_changed_no_file_gets_a_light_check() {
    let run = check(Some("low"), false).await.unwrap();
    assert_eq!(run.effort.as_deref(), Some("low"));
    assert!(run.brief.contains("This task changed no file"));
    assert!(!run.brief.contains("No verify commands are configured"));
}

#[tokio::test]
async fn every_other_check_runs_the_persons_commands() {
    assert!(check(Some("low"), true).await.is_none());
    assert!(check(None, false).await.is_none());
    assert!(check(Some("high"), false).await.is_none());
}
