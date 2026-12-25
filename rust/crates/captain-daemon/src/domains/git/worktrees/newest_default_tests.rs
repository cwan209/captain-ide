//! New work starts from what was merged on the host, not from a checkout nobody pulled (12/23).

use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde_json::json;

use crate::domains::git::worktrees::{WorktreeDeps, Worktrees};
use crate::store::Store;
use crate::testkit::{commit_file, create, init_repo, runtime_at, sh_git, store};

struct Host {
    dir: tempfile::TempDir,
    repo: PathBuf,
    st: Arc<Store>,
    wt: Arc<Worktrees>,
}

fn host() -> Host {
    let dir = tempfile::tempdir().unwrap();
    let repo = dir.path().join("ws");
    init_repo(&repo);
    let bare = dir.path().join("origin.git");
    sh_git(
        dir.path(),
        &["init", "-q", "--bare", "-b", "main", bare.to_str().unwrap()],
    );
    sh_git(&repo, &["remote", "add", "origin", bare.to_str().unwrap()]);
    sh_git(&repo, &["push", "-q", "origin", "main"]);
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
    Host { dir, repo, st, wt }
}

impl Host {
    /// Somebody merges a PR there; this repository hears nothing of it.
    fn merge_there(&self, file: &str) -> String {
        let other = self.dir.path().join("other");
        if !other.exists() {
            let bare = self.dir.path().join("origin.git");
            sh_git(
                self.dir.path(),
                &[
                    "clone",
                    "-q",
                    bare.to_str().unwrap(),
                    other.to_str().unwrap(),
                ],
            );
        }
        commit_file(&other, file, "x\n");
        sh_git(&other, &["push", "-q", "origin", "main"]);
        sh_git(&other, &["rev-parse", "HEAD"])
    }

    /// As with a real host: only pushes to it are looked at to tell it from a remote on this disk.
    fn push_goes_to_a_host(&self) {
        let url = "git@github.com:acme/app.git";
        sh_git(&self.repo, &["remote", "set-url", "--push", "origin", url]);
    }

    async fn base_of_new(&self, title: &str) -> String {
        let t = create(&self.st, json!({ "title": title }));
        self.wt.ensure(&t.id).await.unwrap().base_sha
    }
}

#[tokio::test]
async fn a_new_task_starts_from_what_was_merged_on_origin() {
    let h = host();
    let before = sh_git(&h.repo, &["rev-parse", "main"]);
    let merged = h.merge_there("theirs.txt");
    assert_eq!(h.base_of_new("next").await, merged);
    assert_eq!(
        sh_git(&h.repo, &["rev-parse", "main"]),
        before,
        "the person's own branch stays where it is"
    );
    assert_eq!(h.wt.default_branch(&h.repo).await, "main");
}

/// Real Claude, 12/24: "person: note 9" went to GitHub inside a task's PR.
#[tokio::test]
async fn commits_the_person_did_not_push_stay_out_of_a_pull_request() {
    let h = host();
    h.push_goes_to_a_host();
    let pushed = sh_git(&h.repo, &["rev-parse", "main"]);
    commit_file(&h.repo, "mine.txt", "x\n");
    let t = create(&h.st, json!({"title": "next"}));
    let tree = h.wt.ensure(&t.id).await.unwrap();
    assert_eq!(tree.base_sha, pushed);
    let told = h.wt.persons_commits(&h.repo, &t.id).await.unwrap();
    assert!(told.contains("mine.txt"), "{told}");
    // Brought in with the person's word: no news any more, the ones after it are.
    sh_git(Path::new(&tree.path), &["merge", "-q", "main"]);
    assert_eq!(h.wt.persons_commits(&h.repo, &t.id).await, None);
    commit_file(&h.repo, "later.txt", "x\n");
    let told = h.wt.persons_commits(&h.repo, &t.id).await.unwrap();
    assert!(told.contains("later.txt") && !told.contains("mine.txt"));

    // Both sides moved: what was merged there is in it, too.
    let merged = h.merge_there("theirs.txt");
    let t = create(&h.st, json!({"title": "after"}));
    assert_eq!(h.wt.ensure(&t.id).await.unwrap().base_sha, merged);
    assert!(h.wt.persons_commits(&h.repo, &t.id).await.is_some());

    // The person's change was merged there as another commit.
    let mine = sh_git(&h.repo, &["rev-parse", "main"]);
    let other = h.dir.path().join("other");
    sh_git(&other, &["fetch", "-q", h.repo.to_str().unwrap(), "main"]);
    sh_git(&other, &["cherry-pick", &format!("{mine}~2..{mine}")]);
    sh_git(&other, &["push", "-q", "origin", "main"]);
    let t = create(&h.st, json!({"title": "last"}));
    h.wt.ensure(&t.id).await.unwrap();
    assert_eq!(h.wt.persons_commits(&h.repo, &t.id).await, None);
}

/// Its branch starts from origin's: against the person's own, `theirs.txt` read as the task's work,
/// and the advice for a cancelled one was to revert it.
#[tokio::test]
async fn what_others_merged_is_no_work_of_a_task_when_the_persons_branch_went_its_own_way() {
    let h = host();
    h.push_goes_to_a_host();
    commit_file(&h.repo, "mine.txt", "x\n");
    h.merge_there("theirs.txt");
    let root = create(&h.st, json!({"title": "root", "prPerSubtask": true}));
    let mut kids = Vec::new();
    for title in ["empty", "other"] {
        let t = create(&h.st, json!({"title": title, "parentId": root.id}));
        h.wt.ensure(&t.id).await.unwrap();
        kids.push(t.id);
    }
    assert_eq!(h.wt.still_ships(&kids[0]).await.unwrap(), None);
    let left = h.wt.inspect(&kids[0]).await.unwrap();
    assert!(left.unmerged.is_empty(), "{:?}", left.unmerged);
}

#[tokio::test]
async fn without_a_pull_request_host_the_persons_commits_are_built_on() {
    let h = host();
    h.merge_there("theirs.txt");
    commit_file(&h.repo, "mine.txt", "x\n");
    let mine = sh_git(&h.repo, &["rev-parse", "main"]);
    let t = create(&h.st, json!({"title": "next"}));
    assert_eq!(h.wt.ensure(&t.id).await.unwrap().base_sha, mine);
    assert_eq!(h.wt.persons_commits(&h.repo, &t.id).await, None);
}

#[tokio::test]
async fn an_origin_out_of_reach_does_not_stop_a_task() {
    let h = host();
    let here = sh_git(&h.repo, &["rev-parse", "main"]);
    sh_git(
        &h.repo,
        &["remote", "set-url", "origin", "/nonexistent/origin.git"],
    );
    assert_eq!(h.base_of_new("next").await, here);
}

/// Planned before the PR it waits for was merged: its leader has its branch already.
#[tokio::test]
async fn a_tree_planned_earlier_moves_to_what_was_merged_while_it_has_no_commit() {
    let h = host();
    let root = create(&h.st, json!({"title": "tree"}));
    let own = h.wt.ensure(&root.id).await.unwrap();
    let at = PathBuf::from(&own.path);
    std::fs::write(at.join("notes.md"), "the leader's\n").unwrap();
    assert!(!h.wt.start_from_newest(&root.id).await.unwrap());

    let merged = h.merge_there("theirs.txt");
    assert!(h.wt.start_from_newest(&root.id).await.unwrap());
    assert_eq!(sh_git(&at, &["rev-parse", "HEAD"]), merged);
    assert!(at.join("notes.md").exists());
    let part = create(&h.st, json!({"title": "part", "parentId": root.id}));
    assert_eq!(h.wt.ensure(&part.id).await.unwrap().base_sha, merged);

    // With work of its own it stays: its agents are told what is missing (`waited_for.rs`).
    commit_file(&at, "own.txt", "x\n");
    let own = sh_git(&at, &["rev-parse", "HEAD"]);
    h.merge_there("more.txt");
    assert!(!h.wt.start_from_newest(&root.id).await.unwrap());
    assert_eq!(sh_git(&at, &["rev-parse", "HEAD"]), own);
}

#[tokio::test]
async fn a_clone_of_one_branch_notes_what_it_pushes() {
    let h = host();
    let only = "+refs/heads/main:refs/remotes/origin/main";
    sh_git(&h.repo, &["config", "remote.origin.fetch", only]);
    for file in ["a.txt", "b.txt"] {
        sh_git(&h.repo, &["checkout", "-q", "-B", "quoll/a"]);
        commit_file(&h.repo, file, "x\n");
        assert_eq!(h.wt.push(&h.repo, "quoll/a").await.code, 0);
        assert_eq!(
            sh_git(&h.repo, &["rev-parse", "refs/remotes/origin/quoll/a"]),
            sh_git(&h.repo, &["rev-parse", "HEAD"])
        );
        // By these words Quoll knows its own commits there from somebody else's.
        let why = ["reflog", "-1", "--format=%gs", "origin/quoll/a"];
        assert_eq!(sh_git(&h.repo, &why), "update by push");
    }
    // Refused, it notes nothing.
    let sent = sh_git(&h.repo, &["rev-parse", "HEAD"]);
    sh_git(&h.repo, &["reset", "-q", "--hard", "main"]);
    commit_file(&h.repo, "c.txt", "x\n");
    assert_ne!(h.wt.push(&h.repo, "quoll/a").await.code, 0);
    assert_eq!(
        sh_git(&h.repo, &["rev-parse", "refs/remotes/origin/quoll/a"]),
        sent
    );
}
