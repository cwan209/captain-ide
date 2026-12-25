use std::path::PathBuf;
use std::sync::Arc;

use serde_json::json;

use crate::domains::git::worktrees::{WorktreeDeps, Worktrees};
use crate::store::Store;
use crate::testkit::{commit_file, create, init_repo, runtime_at, sh_git, store};

struct New {
    dir: tempfile::TempDir,
    repo: PathBuf,
    st: Arc<Store>,
    wt: Arc<Worktrees>,
}

/// A repository right after `git init`.
fn new() -> New {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("ws");
    std::fs::create_dir(&repo).unwrap();
    sh_git(&repo, &["init", "-q", "-b", "trunk"]);
    let home = dir.path().join("home");
    let st = store(&runtime_at(&home));
    let wt = Worktrees::new(WorktreeDeps {
        store: Arc::clone(&st),
        workspace: repo.clone(),
        worktrees_dir: home.join("worktrees"),
        git_env: None,
        on_removed: None,
        integration: None,
    });
    New { dir, repo, st, wt }
}

#[tokio::test]
async fn a_task_starts_and_the_persons_files_stay_as_they_are() {
    let h = new();
    std::fs::write(h.repo.join("notes.md"), "mine\n").unwrap();
    std::fs::write(h.repo.join("staged.md"), "mine\n").unwrap();
    std::fs::write(h.repo.join(".gitignore"), "secret\n").unwrap();
    std::fs::write(h.repo.join("secret"), "x\n").unwrap();
    sh_git(&h.repo, &["add", "staged.md"]);
    let status = sh_git(&h.repo, &["status", "--porcelain"]);

    let (a, b) = (
        create(&h.st, json!({"title": "a", "phase": "approved"})),
        create(&h.st, json!({"title": "b", "phase": "approved"})),
    );
    let (one, two) = tokio::join!(h.wt.ensure(&a.id), h.wt.ensure(&b.id));
    assert_eq!(one.unwrap().base_sha, two.unwrap().base_sha);
    let log = ["log", "--format=%s", "trunk"];
    assert_eq!(sh_git(&h.repo, &log), "Initial commit");
    assert_eq!(sh_git(&h.repo, &["ls-tree", "trunk"]), "");
    assert_eq!(sh_git(&h.repo, &["status", "--porcelain"]), status);

    let told = h.wt.persons_commits(&h.repo, &a.id).await.unwrap();
    assert!(
        told.contains(": .gitignore, notes.md, staged.md."),
        "{told}"
    );
    // Once there is something to start from, nothing is said.
    commit_file(&h.repo, "src.txt", "x\n");
    let c = create(&h.st, json!({"title": "c", "phase": "approved"}));
    h.wt.ensure(&c.id).await.unwrap();
    assert_eq!(h.wt.persons_commits(&h.repo, &c.id).await, None);
}

#[tokio::test]
async fn an_empty_repository_with_no_files_says_nothing() {
    let h = new();
    let t = create(&h.st, json!({"title": "a", "phase": "approved"}));
    h.wt.ensure(&t.id).await.unwrap();
    assert_eq!(h.wt.persons_commits(&h.repo, &t.id).await, None);
}

#[tokio::test]
async fn what_its_remote_has_comes_before_a_commit_of_our_own() {
    let h = new();
    let there = h.dir.path().join("there");
    init_repo(&there);
    sh_git(
        &h.repo,
        &["remote", "add", "origin", there.to_str().unwrap()],
    );
    let t = create(&h.st, json!({"title": "a", "phase": "approved"}));
    let got = h.wt.ensure(&t.id).await.unwrap();
    assert_eq!(got.base_sha, sh_git(&there, &["rev-parse", "main"]));
}

#[tokio::test]
async fn an_empty_remote_gets_the_branch_that_pull_requests_go_to() {
    let h = new();
    let hub = h.dir.path().join("hub.git");
    sh_git(
        h.dir.path(),
        &["init", "-q", "--bare", hub.to_str().unwrap()],
    );
    sh_git(&h.repo, &["remote", "add", "origin", hub.to_str().unwrap()]);
    let t = create(&h.st, json!({"title": "a", "phase": "approved"}));
    let got = h.wt.ensure(&t.id).await.unwrap();
    assert_eq!(got.base_sha, sh_git(&hub, &["rev-parse", "trunk"]));
}

#[tokio::test]
async fn no_second_beginning_beside_a_remote_that_is_away() {
    let h = new();
    let gone = h.dir.path().join("gone");
    sh_git(
        &h.repo,
        &["remote", "add", "origin", gone.to_str().unwrap()],
    );
    let t = create(&h.st, json!({"title": "a", "phase": "approved"}));
    let e = h.wt.ensure(&t.id).await.unwrap_err();
    assert!(
        e.body.message.contains("has no commit"),
        "{}",
        e.body.message
    );
    assert_eq!(sh_git(&h.repo, &["for-each-ref"]), "");
}
