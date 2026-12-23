use std::path::{Path, PathBuf};

use captain_core::Task;
use serde_json::json;

use super::super::Worktrees;
use super::super::tests::{Fx, fx};
use crate::testkit::{commit_file, create, init_repo, sh_git};

const LOCAL: [&str; 2] = ["-c", "protocol.file.allow=always"];

struct Sub {
    f: Fx,
    task: Task,
    /// The submodule in the task's worktree, and the repository it was cloned from.
    lib: PathBuf,
    origin: PathBuf,
    _dir: tempfile::TempDir,
}

/// A repository with a submodule `lib`, checked out in a task's worktree.
async fn sub() -> Sub {
    let f = fx();
    let dir = tempfile::tempdir().unwrap();
    let origin = dir.path().join("lib-origin");
    init_repo(&origin);
    sh_git(&origin, &["config", "receive.denyCurrentBranch", "ignore"]);
    let repo = f.wt.repo_for(None).await.unwrap();
    let repo = Path::new(&repo);
    let url = origin.to_str().unwrap();
    let mut args = LOCAL.to_vec();
    args.extend(["submodule", "add", "-q", url, "lib"]);
    sh_git(repo, &args);
    sh_git(repo, &["commit", "-q", "-m", "add lib"]);
    let task = create(&f.store, json!({"title": "t"}));
    let w = PathBuf::from(f.wt.ensure(&task.id).await.unwrap().path);
    let mut args = LOCAL.to_vec();
    args.extend(["submodule", "update", "-q", "--init"]);
    sh_git(&w, &args);
    let lib = w.join("lib");
    Sub {
        f,
        task,
        lib,
        origin,
        _dir: dir,
    }
}

impl Sub {
    /// A commit in the submodule, and its new pointer committed: `git status` is clean.
    fn commit_in_lib(&self) {
        commit_file(&self.lib, "a.txt", "a");
        let w = self.lib.parent().unwrap();
        sh_git(w, &["add", "lib"]);
        sh_git(w, &["commit", "-q", "-m", "bump lib"]);
        assert_eq!(sh_git(w, &["status", "--porcelain"]), "");
    }
}

#[tokio::test]
async fn unpushed_submodule_commits_block_archive_and_delete() {
    let s = sub().await;
    s.commit_in_lib();
    let state = s.f.wt.inspect(&s.task.id).await.unwrap();
    let e = s.f.wt.save_dirty(&state, false).await.unwrap_err();
    assert!(e.body.message.contains("not pushed"), "{}", e.body.message);
    let data = e.body.data.unwrap();
    assert_eq!(
        data["dirtyWorktrees"][0]["files"],
        json!(["lib (commits not pushed)"])
    );
    assert!(Worktrees::refuse_dirty(&state, false).is_err());
    assert!(Worktrees::refuse_dirty(&state, true).is_ok());
}

#[tokio::test]
async fn pushed_or_untouched_submodules_do_not() {
    let s = sub().await;
    let state = s.f.wt.inspect(&s.task.id).await.unwrap();
    assert!(state.dirty.is_empty(), "{:?}", state.dirty);
    s.commit_in_lib();
    sh_git(&s.lib, &["push", "-q", "origin", "HEAD:refs/heads/new"]);
    let state = s.f.wt.inspect(&s.task.id).await.unwrap();
    assert!(state.dirty.is_empty(), "{:?}", state.dirty);
}

/// A submodule fetched by commit id is on no remote branch, yet the task made none of it.
#[tokio::test]
async fn the_commit_a_task_started_from_is_not_its_work() {
    let s = sub().await;
    let refs = sh_git(&s.lib, &["for-each-ref", "--format=%(refname)"]);
    for r in refs.lines().filter(|r| r.starts_with("refs/remotes/")) {
        sh_git(&s.lib, &["update-ref", "--no-deref", "-d", r]);
    }
    let state = s.f.wt.inspect(&s.task.id).await.unwrap();
    assert!(state.dirty.is_empty(), "{:?}", state.dirty);
    assert!(s.origin.exists());
}

/// A repository made inside the worktree and committed as a bare pointer has no remote at all.
#[tokio::test]
async fn a_repository_committed_as_a_pointer_blocks_too() {
    let f = fx();
    let t = create(&f.store, json!({"title": "t"}));
    let w = PathBuf::from(f.wt.ensure(&t.id).await.unwrap().path);
    init_repo(&w.join("inner"));
    sh_git(&w, &["add", "inner"]);
    sh_git(&w, &["commit", "-q", "-m", "inner"]);
    let state = f.wt.inspect(&t.id).await.unwrap();
    assert_eq!(state.dirty[0].files, ["inner (commits not pushed)"]);
}

#[tokio::test]
async fn a_cache_a_test_run_leaves_in_a_submodule_is_no_change() {
    let s = sub().await;
    let w = s.lib.parent().unwrap();
    let before = s.f.wt.state(w).await;
    std::fs::create_dir(s.lib.join("__pycache__")).unwrap();
    std::fs::write(s.lib.join("__pycache__/x.pyc"), "x").unwrap();
    assert_eq!(s.f.wt.state(w).await, before);
    std::fs::write(s.lib.join("new.txt"), "x").unwrap();
    assert_ne!(s.f.wt.state(w).await, before);
}
