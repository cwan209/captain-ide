use std::path::{Path, PathBuf};

use captain_core::{Task, TaskIntent};

use super::super::landing::tests::Setup;
use super::*;
use crate::testkit::{commit_file, sh_git};

/// A task whose branch is on origin, its PR's reviewer with a clone, and one more commit here.
struct Reviewed {
    s: Setup,
    t: Task,
    branch: String,
    /// The task's worktree.
    dir: PathBuf,
    reviewer: PathBuf,
}

async fn reviewed() -> Reviewed {
    let s = Setup::new();
    let origin = s.home.join("origin.git");
    let url = origin.to_str().unwrap();
    sh_git(&s.ws, &["clone", "-q", "--bare", ".", url]);
    sh_git(&s.ws, &["remote", "add", "origin", url]);
    let t = s.work("a", "a.txt", "one\n").await;
    let branch = format!("captain/{}", t.id);
    sh_git(&s.ws, &["push", "-q", "origin", &branch]);
    let reviewer = s.home.join("reviewer");
    let to = reviewer.to_str().unwrap();
    sh_git(&s.ws, &["clone", "-q", "-b", &branch, url, to]);
    let rec = s.st.query(|c| c.worktree_for_task(&t.id)).unwrap();
    let dir = PathBuf::from(rec.unwrap().path);
    commit_file(&dir, "b.txt", "later\n");
    Reviewed {
        s,
        t,
        branch,
        dir,
        reviewer,
    }
}

impl Reviewed {
    fn origin_has(&self, file: &str) -> String {
        let at = format!("{}:{file}", self.branch);
        sh_git(&self.s.home.join("origin.git"), &["show", &at])
    }

    async fn push(&self) -> bool {
        let pushed = self.s.ship.pushed(&self.t, &self.s.ws, &self.branch).await;
        pushed.unwrap()
    }
}

#[tokio::test]
async fn a_reviewers_commit_is_merged_in_and_both_go_out() {
    let r = reviewed().await;
    commit_file(&r.reviewer, "review.txt", "theirs\n");
    sh_git(&r.reviewer, &["push", "-q"]);
    // An IDE that fetches by itself must not make it look any different.
    sh_git(&r.s.ws, &["fetch", "-q", "origin"]);
    assert!(r.push().await);
    assert_eq!(r.origin_has("review.txt"), "theirs");
    assert_eq!(r.origin_has("b.txt"), "later");
    assert!(r.dir.join("review.txt").exists());
    assert!(r.s.asks().is_empty(), "{:?}", r.s.asks());
    let said = logged(&r.s.st, &r.t.id).unwrap().join("\n");
    assert!(said.contains("Somebody pushed 1 commit(s)"), "{said}");
}

#[tokio::test]
async fn a_conflict_with_a_reviewer_goes_to_the_tasks_agent() {
    let r = reviewed().await;
    commit_file(&r.reviewer, "b.txt", "theirs\n");
    sh_git(&r.reviewer, &["push", "-q"]);
    r.s.passed(&r.t);
    let head = sh_git(&r.dir, &["rev-parse", "HEAD"]);
    assert!(!r.push().await);
    assert_eq!(r.origin_has("b.txt"), "theirs");
    assert_eq!(sh_git(&r.dir, &["rev-parse", "HEAD"]), head);
    assert_eq!(sh_git(&r.dir, &["status", "--porcelain"]), "");
    let now = r.s.st.query(|c| c.task_get(&r.t.id)).unwrap().task.task;
    assert_eq!(now.intent, TaskIntent::Todo);
    let starts = r.s.started();
    let brief = &starts.last().unwrap().brief;
    let merge = format!("Run `git merge refs/remotes/origin/{}`", r.branch);
    assert!(brief.contains(&merge), "{brief}");
    assert!(r.s.asks().is_empty(), "{:?}", r.s.asks());
}

async fn rewritten_branch(fetched: bool) {
    let r = reviewed().await;
    let git = |args: &[&str]| sh_git(&r.reviewer, args);
    git(&["reset", "-q", "--soft", "origin/main"]);
    git(&["commit", "-q", "-m", "squashed by hand"]);
    git(&["push", "-q", "-f"]);
    let theirs = git(&["rev-parse", "HEAD"]);
    if fetched {
        sh_git(&r.s.ws, &["fetch", "-q", "origin"]);
    }
    assert!(!r.push().await);
    let origin = r.s.home.join("origin.git");
    assert_eq!(sh_git(&origin, &["rev-parse", &r.branch]), theirs);
    let asks = r.s.asks();
    assert_eq!(asks.len(), 1);
    assert!(asks[0].contains("somebody rewrote that branch"), "{asks:?}");
    // The command on the card does what it says.
    let command = asks[0].split_once("in place of theirs: ").unwrap().1;
    let mut sh = std::process::Command::new("sh");
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GIT_") {
            sh.env_remove(k);
        }
    }
    let ran = sh
        .args(["-c", command])
        .current_dir(Path::new("/"))
        .status();
    assert!(ran.unwrap().success());
    assert_eq!(r.origin_has("b.txt"), "later");
}

#[tokio::test]
async fn a_branch_rewritten_on_origin_is_the_persons_to_decide() {
    rewritten_branch(false).await;
}

#[tokio::test]
async fn a_rewrite_is_noticed_when_it_was_fetched_already() {
    rewritten_branch(true).await;
}
