use std::path::PathBuf;

use captain_core::TaskIntent;
use serde_json::json;

use super::super::tests::{Fx, fx};
use super::*;
use crate::testkit::{commit_file, create, set_intent, sh_git};

struct Tree {
    f: Fx,
    id: String,
    dir: PathBuf,
    branch: String,
}

/// A task with one commit on its own branch.
async fn tree() -> Tree {
    let f = fx();
    let id = create(&f.store, json!({"title": "t"})).id;
    let w = f.wt.ensure(&id).await.unwrap();
    let dir = PathBuf::from(&w.path);
    commit_file(&dir, "one.txt", "1");
    Tree {
        f,
        id,
        dir,
        branch: w.branch,
    }
}

impl Tree {
    fn git(&self, args: &[&str]) -> String {
        sh_git(&self.dir, args).trim().to_owned()
    }

    fn repo(&self) -> PathBuf {
        self.f.tmp.path().join("ws")
    }

    fn tip(&self) -> String {
        sh_git(&self.repo(), &["rev-parse", &self.branch])
            .trim()
            .to_owned()
    }

    async fn settle(&self) -> OnBranch {
        self.f.wt.settle_branch(&self.id).await.unwrap()
    }

    async fn archive(&self) {
        let state = self.f.wt.inspect(&self.id).await.unwrap();
        self.f.wt.remove_subtree(&state).await.unwrap();
        assert!(!self.dir.exists());
    }
}

#[tokio::test]
async fn commits_on_a_detached_head_move_to_the_branch() {
    let t = tree().await;
    assert_eq!(t.settle().await, OnBranch::Yes);
    t.git(&["checkout", "-q", "--detach"]);
    commit_file(&t.dir, "two.txt", "2");
    std::fs::write(t.dir.join("wip.txt"), "wip").unwrap();
    let head = t.git(&["rev-parse", "HEAD"]);
    assert_ne!(t.tip(), head);
    assert_eq!(
        t.settle().await,
        OnBranch::Moved("a detached HEAD".to_owned())
    );
    assert_eq!(t.tip(), head);
    assert_eq!(t.git(&["symbolic-ref", "--short", "HEAD"]), t.branch);
    assert_eq!(t.git(&["status", "--porcelain"]), "?? wip.txt");
    assert_eq!(t.settle().await, OnBranch::Yes);
}

/// The person's main and origin's had moved apart: what others merged on GitHub made the worker's
/// commits look like somebody else's (exploratory HS158, 12/24).
#[tokio::test]
async fn what_the_worker_took_in_from_origin_is_not_in_the_way() {
    let t = tree().await;
    let ws = t.repo();
    let start = sh_git(&ws, &["rev-parse", "main"]);
    commit_file(&ws, "theirs.txt", "x");
    let theirs = sh_git(&ws, &["rev-parse", "main"]);
    sh_git(
        &ws,
        &["update-ref", "refs/remotes/origin/main", theirs.trim()],
    );
    sh_git(&ws, &["reset", "-q", "--hard", start.trim()]);
    commit_file(&ws, "mine.txt", "x");
    t.git(&["checkout", "-q", "--detach"]);
    t.git(&["merge", "-q", "--no-edit", "refs/remotes/origin/main"]);
    let head = t.git(&["rev-parse", "HEAD"]);
    assert!(matches!(t.settle().await, OnBranch::Moved(_)));
    assert_eq!(t.tip(), head);
}

#[tokio::test]
async fn a_branch_the_worker_made_or_renamed_counts_and_stays() {
    let t = tree().await;
    t.git(&["checkout", "-q", "-b", "feat/login"]);
    commit_file(&t.dir, "two.txt", "2");
    let head = t.git(&["rev-parse", "HEAD"]);
    let moved = OnBranch::Moved("branch feat/login".to_owned());
    assert_eq!(t.settle().await, moved);
    assert_eq!(t.tip(), head);
    assert_eq!(t.git(&["rev-parse", "feat/login"]), head);

    t.git(&["branch", "-D", "feat/login"]);
    t.git(&["branch", "-m", "feat/login"]);
    assert_eq!(t.settle().await, moved);
    assert_eq!(t.tip(), head);
}

#[tokio::test]
async fn work_that_does_not_follow_the_branch_is_left_alone() {
    let t = tree().await;
    let tip = t.tip();
    t.git(&["checkout", "-q", "--detach", "HEAD~1"]);
    assert!(matches!(t.settle().await, OnBranch::Elsewhere(_)));
    commit_file(&t.dir, "two.txt", "2");
    let head = t.git(&["rev-parse", "HEAD"]);
    let OnBranch::Stray(why) = t.settle().await else {
        panic!("not reported");
    };
    assert!(why.contains("has 1 commit(s)"), "{why}");
    assert_eq!(t.tip(), tip);
    assert_eq!(t.git(&["rev-parse", "HEAD"]), head);

    // Another task's branch is never taken for this one's work.
    let other = tree().await;
    other.git(&["checkout", "-q", "-b", "captain/other"]);
    commit_file(&other.dir, "two.txt", "2");
    assert!(matches!(other.settle().await, OnBranch::Stray(_)));
}

#[tokio::test]
async fn a_rebase_under_way_is_not_taken_for_the_result() {
    let t = tree().await;
    let tip = t.tip();
    commit_file(&t.repo(), "main.txt", "m");
    let onto = sh_git(&t.repo(), &["rev-parse", "HEAD"]);
    let editor = "sed -i.bak s/^pick/edit/";
    t.git(&[
        "-c",
        &format!("sequence.editor={editor}"),
        "rebase",
        "-q",
        "-i",
        onto.trim(),
    ]);
    let OnBranch::Stray(why) = t.settle().await else {
        panic!("not reported");
    };
    assert!(why.contains("a rebase there is not finished"), "{why}");
    assert_eq!(t.tip(), tip);
}

#[tokio::test]
async fn archiving_keeps_every_commit() {
    let t = tree().await;
    t.git(&["checkout", "-q", "--detach"]);
    commit_file(&t.dir, "two.txt", "2");
    let head = t.git(&["rev-parse", "HEAD"]);
    t.archive().await;
    assert_eq!(t.tip(), head);

    let t = tree().await;
    let tip = t.tip();
    t.git(&["checkout", "-q", "--detach", "HEAD~1"]);
    commit_file(&t.dir, "two.txt", "2");
    let head = t.git(&["rev-parse", "HEAD"]);
    t.archive().await;
    assert_eq!(t.tip(), tip);
    let kept = format!("{}-saved-{}", t.branch, &head[..8]);
    assert_eq!(sh_git(&t.repo(), &["rev-parse", &kept]).trim(), head);
}

#[tokio::test]
async fn a_finished_subtask_is_merged_or_reported() {
    let f = fx();
    let root = create(&f.store, json!({"title": "root"}));
    let into = f.wt.ensure(&root.id).await.unwrap();
    for (at, reported) in [("HEAD", false), ("HEAD~1", true)] {
        let kid = create(&f.store, json!({"title": at, "parentId": root.id}));
        let w = f.wt.ensure(&kid.id).await.unwrap();
        let dir = PathBuf::from(&w.path);
        let file = format!("{}.txt", kid.id);
        commit_file(&dir, "same.txt", at);
        sh_git(&dir, &["checkout", "-q", "--detach", at]);
        commit_file(&dir, &file, "work");
        set_intent(&f.store, &kid.id, TaskIntent::Done);
        let problems = f.wt.integrate(&root.id).await.unwrap();
        assert_eq!(!problems.is_empty(), reported, "{problems:?}");
        assert_eq!(!Path::new(&into.path).join(&file).exists(), reported);
        assert!(problems.iter().all(|p| p.detail.contains("commit(s)")));
    }
}

/// `feature/person` with one commit past main, as it was before the task ran.
fn persons_branch(t: &Tree) -> String {
    let repo = t.repo();
    sh_git(&repo, &["checkout", "-q", "-b", "feature/person"]);
    commit_file(&repo, "person.txt", "half done");
    let sha = sh_git(&repo, &["rev-parse", "HEAD"]).trim().to_owned();
    sh_git(&repo, &["checkout", "-q", "main"]);
    sha
}

/// Exploratory G35 (12/22): the branch a worker only looked at landed on main.
#[tokio::test]
async fn somebody_elses_commits_are_never_taken_for_the_tasks() {
    let f = fx();
    let id = create(&f.store, json!({"title": "t"})).id;
    let w = f.wt.ensure(&id).await.unwrap();
    let (dir, branch) = (PathBuf::from(&w.path), w.branch);
    let t = Tree { f, id, dir, branch };
    let theirs = persons_branch(&t);
    let tip = t.tip();
    for how in [&["feature/person"][..], &["--detach", &theirs]] {
        t.git(&[&["checkout", "-q"], how].concat());
        assert!(
            matches!(t.settle().await, OnBranch::Elsewhere(_)),
            "{how:?}"
        );
        assert_eq!(t.tip(), tip);
    }
    commit_file(&t.dir, "mine.txt", "m");
    let OnBranch::Stray(why) = t.settle().await else {
        panic!("not reported");
    };
    assert!(why.contains("1 of the 2 commit(s)"), "{why}");
    assert_eq!(t.tip(), tip);

    // What the task made itself, on a branch that starts where its own does, is still taken.
    t.git(&["checkout", "-q", "--detach", &tip]);
    t.git(&["cherry-pick", "feature/person"]);
    assert!(matches!(t.settle().await, OnBranch::Moved(_)));
}

#[tokio::test]
async fn a_variant_that_shows_somebody_elses_branch_does_not_keep_it_as_its_work() {
    let t = tree().await;
    let tip = t.tip();
    // Follows the variant's branch, so only whose it is tells.
    t.git(&["branch", "feature/person"]);
    let other = t.f.tmp.path().join("other");
    let at = other.to_string_lossy().into_owned();
    t.git(&["worktree", "add", "-q", &at, "feature/person"]);
    commit_file(&other, "person.txt", "half done");
    t.git(&["checkout", "-q", "--detach", "feature/person"]);
    let kept = t.f.wt.keep_on_own_branch(&t.dir, &t.branch, &tip).await;
    assert!(!kept.unwrap());
    assert_eq!(t.tip(), tip);
}
