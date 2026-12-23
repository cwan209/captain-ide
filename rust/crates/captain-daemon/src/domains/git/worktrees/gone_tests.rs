use std::path::PathBuf;

use serde_json::json;

use super::super::OnBranch;
use super::super::tests::{Fx, fx};
use crate::testkit::{commit_file, create, sh_git};

struct Task {
    f: Fx,
    id: String,
    dir: PathBuf,
    branch: String,
}

/// A task with one commit.
async fn task() -> Task {
    let f = fx();
    let id = create(&f.store, json!({"title": "t"})).id;
    let w = f.wt.ensure(&id).await.unwrap();
    let dir = PathBuf::from(&w.path);
    commit_file(&dir, "one.txt", "1\n");
    Task {
        f,
        id,
        dir,
        branch: w.branch,
    }
}

impl Task {
    fn repo(&self) -> PathBuf {
        self.f.tmp.path().join("ws")
    }

    fn leave_a_shell(&self) {
        std::fs::remove_dir_all(&self.dir).unwrap();
        std::fs::create_dir_all(self.dir.join(".claude/.cc-writes")).unwrap();
    }
}

/// Real Claude, 12/23: a new worker started in the empty directory, or none could.
#[tokio::test]
async fn a_directory_deleted_under_its_agent_is_made_again() {
    let t = task().await;
    for prune in [false, true] {
        t.leave_a_shell();
        if prune {
            sh_git(&t.repo(), &["worktree", "prune"]);
        }
        let w = t.f.wt.ensure(&t.id).await.unwrap();
        assert!(w.created, "prune: {prune}");
        assert!(t.dir.join("one.txt").exists());
        assert_eq!(sh_git(&t.dir, &["status", "--porcelain"]), "");
    }
}

#[tokio::test]
async fn files_somebody_left_there_are_never_deleted() {
    let t = task().await;
    t.leave_a_shell();
    std::fs::write(t.dir.join(".claude/notes.md"), "mine\n").unwrap();
    sh_git(&t.repo(), &["worktree", "prune"]);
    let e = t.f.wt.ensure(&t.id).await.unwrap_err();
    assert!(e.body.message.contains("is not a worktree"), "{e}");
    assert!(t.dir.join(".claude/notes.md").exists());
}

#[tokio::test]
async fn a_worktree_that_lost_its_git_file_gets_it_back_with_its_edits() {
    let t = task().await;
    std::fs::write(t.dir.join("one.txt"), "edited\n").unwrap();
    std::fs::remove_file(t.dir.join(".git")).unwrap();
    let w = t.f.wt.ensure(&t.id).await.unwrap();
    assert!(!w.created);
    assert_eq!(sh_git(&t.dir, &["status", "--porcelain"]), "M one.txt");
    let on = sh_git(&t.dir, &["symbolic-ref", "--short", "HEAD"]);
    assert_eq!(on, t.branch);
}

#[tokio::test]
async fn commits_after_the_branch_was_deleted_still_merge() {
    let t = task().await;
    let full = format!("refs/heads/{}", t.branch);
    sh_git(&t.repo(), &["update-ref", "-d", &full]);
    commit_file(&t.dir, "two.txt", "2\n");
    let alone = sh_git(&t.dir, &["rev-parse", "HEAD"]);
    assert_eq!(sh_git(&t.dir, &["rev-list", "--count", "HEAD"]), "1");

    for _ in 0..2 {
        assert_eq!(t.f.wt.settle_branch(&t.id).await.unwrap(), OnBranch::Yes);
        let own = sh_git(&t.dir, &["log", "--format=%H", "main..HEAD"]);
        assert_eq!(own.lines().count(), 2, "{own}");
        assert!(own.contains(&alone), "{own}");
    }
    assert_eq!(sh_git(&t.dir, &["status", "--porcelain"]), "");
    let names = sh_git(&t.dir, &["diff", "--name-only", "main...HEAD"]);
    assert_eq!(names, "one.txt\ntwo.txt");
    sh_git(&t.repo(), &["merge", "-q", "--ff-only", &t.branch]);
}

/// Its uncommitted work was offered for deletion, and starting the task said "move it away".
#[tokio::test]
async fn a_moved_captain_folder_keeps_its_work_and_says_how_to_go_on() {
    let t = task().await;
    std::fs::write(t.dir.join("unsaved.txt"), "work\n").unwrap();
    // The row of a daemon whose Captain folder was at another place then.
    let old = "/gone/.captain/worktrees/x";
    let p = captain_core::RecordWorktreeParams {
        task_id: t.id.clone(),
        repo: t.repo().to_string_lossy().into_owned(),
        path: old.to_owned(),
        branch: t.branch.clone(),
        base_sha: String::new(),
    };
    t.f.store
        .command_as("system", |c, ctx| c.worktree_record(ctx, &p))
        .unwrap();
    assert!(t.f.wt.orphans().unwrap().is_empty());
    let e = t.f.wt.ensure(&t.id).await.unwrap_err();
    assert!(
        e.to_string().contains("was moved from /gone/.captain"),
        "{e}"
    );
    assert!(e.body.hint.unwrap().contains("'/gone/.captain'"));
    assert!(t.dir.join("unsaved.txt").exists());
}
