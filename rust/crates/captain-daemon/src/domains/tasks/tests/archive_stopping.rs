//! An archive as the desktop app asks for it: with `stopRuns`.

use super::*;
use crate::testkit::{RunCall, init_repo, live_run};

/// A task with a file nobody committed: its id, its worktree and the file.
async fn at_work(h: &Harness) -> (String, String, std::path::PathBuf) {
    let t = h.ok("task.create", json!({"title": "at work"})).await;
    let id = t["task"]["id"].as_str().unwrap().to_owned();
    let w = h.domains.worktrees.ensure(&id).await.unwrap();
    let wip = Path::new(&w.path).join("wip.txt");
    std::fs::write(&wip, "x").unwrap();
    (id, w.path, wip)
}

#[tokio::test]
async fn uncommitted_work_comes_back_after_an_archive_that_stops_runs() {
    let h = Harness::new(true).await;
    let (id, path, wip) = at_work(&h).await;
    h.ok("task.archive", json!({"id": id, "stopRuns": true}))
        .await;
    assert!(!Path::new(&path).exists());
    h.ok("task.unarchive", json!({"id": id})).await;
    // The file exists a moment before git has written its content.
    for _ in 0..600 {
        if std::fs::read_to_string(&wip).is_ok_and(|t| t == "x") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(std::fs::read_to_string(&wip).unwrap(), "x");
}

#[tokio::test]
async fn a_refused_archive_leaves_the_worktree_and_the_work() {
    let h = Harness::new(true).await;
    let (id, path, wip) = at_work(&h).await;
    // The fake one never ends, however often it is stopped.
    live_run(&h.store, Some(&id), RunRole::Worker);
    let stops = || {
        let calls = h.runs.calls();
        calls
            .iter()
            .filter(|c| matches!(c, RunCall::Stop(_)))
            .count()
    };
    let refused = async || {
        let p = json!({"id": id, "stopRuns": true});
        let e = h.user("task.archive", p).await.unwrap_err();
        assert_eq!(std::fs::read_to_string(&wip).unwrap(), "x");
        let t = h.ok("task.get", json!({"id": id})).await;
        assert_eq!(t["task"]["archivedAt"], json!(null));
        assert!(!h.domains.worktrees.has_saved(&id).await.unwrap());
        e
    };
    refused().await;
    let tried = stops();
    assert!(tried > 0);
    // Work that cannot be kept refuses it before any agent is stopped.
    init_repo(&Path::new(&path).join("vendored"));
    let e = refused().await;
    assert_eq!(e.data.unwrap()["dirtyWorktrees"][0]["taskId"], id);
    assert_eq!(stops(), tried);
}
