//! A daemon that ended in the middle of an archive.

use super::*;

/// The daemon ended after the task was archived and before its worktree was removed.
#[tokio::test]
async fn a_restart_finishes_an_archive_that_was_cut_off() {
    let h = Harness::new(true).await;
    let mut ids = Vec::new();
    for title in ["archived", "at work"] {
        let t = h.ok("task.create", json!({"title": title})).await;
        ids.push(t["task"]["id"].as_str().unwrap().to_owned());
    }
    let w = h.domains.worktrees.ensure(&ids[0]).await.unwrap();
    let other = h.domains.worktrees.ensure(&ids[1]).await.unwrap();
    let wip = Path::new(&w.path).join("wip.txt");
    std::fs::write(&wip, "x").unwrap();
    let state = h.domains.worktrees.inspect(&ids[0]).await.unwrap();
    h.domains.worktrees.save_dirty(&state, false).await.unwrap();
    let p = captain_core::domains::tasks::IdParams::new(ids[0].clone());
    h.domains
        .tasks
        .store
        .command_as("user", |c, ctx| c.task_archive(ctx, &p))
        .unwrap();
    assert!(wip.exists());
    h.domains.tasks.run_pending_cleanups().await.unwrap();
    assert!(!Path::new(&w.path).exists());
    assert!(Path::new(&other.path).exists());
    h.ok("task.unarchive", json!({"id": ids[0]})).await;
    for _ in 0..600 {
        if std::fs::read_to_string(&wip).is_ok_and(|t| t == "x") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(std::fs::read_to_string(&wip).unwrap(), "x");
}

/// It ended while git was deleting that worktree, which takes a while with dependencies in it:
/// what git had deleted by then was kept as the task's own work, and came back with the task.
#[tokio::test]
async fn files_a_cut_off_archive_deleted_come_back_with_the_task() {
    for gone in ["README.md", ".git"] {
        let h = Harness::new(true).await;
        let t = h.ok("task.create", json!({"title": "archived"})).await;
        let id = t["task"]["id"].as_str().unwrap().to_owned();
        let w = h.domains.worktrees.ensure(&id).await.unwrap();
        let (wip, readme) = (
            Path::new(&w.path).join("wip.txt"),
            Path::new(&w.path).join("README.md"),
        );
        assert!(readme.exists());
        std::fs::write(&wip, "x").unwrap();
        let state = h.domains.worktrees.inspect(&id).await.unwrap();
        h.domains.worktrees.save_dirty(&state, false).await.unwrap();
        let p = captain_core::domains::tasks::IdParams::new(id.clone());
        h.domains
            .tasks
            .store
            .command_as("user", |c, ctx| c.task_archive(ctx, &p))
            .unwrap();
        std::fs::remove_file(Path::new(&w.path).join(gone)).unwrap();
        h.domains.tasks.run_pending_cleanups().await.unwrap();
        assert!(!Path::new(&w.path).exists(), "{gone}");
        h.ok("task.unarchive", json!({"id": id})).await;
        for _ in 0..200 {
            if wip.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(wip.exists() && readme.exists(), "{gone}");
    }
}
