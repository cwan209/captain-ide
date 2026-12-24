//! `worktrees/own_work.rs`, with landings as they really happen.

use std::path::Path;

use captain_core::{Task, TaskIntent};
use serde_json::json;

use super::landing::tests::Setup;
use crate::domains::code::Code;
use crate::domains::code::service::DiffParams;
use crate::domains::git::worktrees::OwnWork;
use crate::testkit::{commit_file, create, set_intent, sh_git};

fn head(s: &Setup) -> String {
    sh_git(&s.ws, &["rev-parse", "main"])
}

async fn own(s: &Setup, t: &Task) -> OwnWork {
    let rec = s.st.query(|c| c.worktree_for_task(&t.id)).unwrap();
    s.wt.own_work(&rec.unwrap()).await.unwrap()
}

/// The files the verifier's diffs show.
async fn judged(s: &Setup, t: &Task) -> Vec<String> {
    let own = own(s, t).await;
    let mut ranges = vec![(own.base, s.wt.branch_of(&t.id))];
    ranges.extend(own.landed);
    let mut files: Vec<String> = Vec::new();
    for (from, to) in ranges {
        let names = sh_git(&s.ws, &["diff", "--name-only", &from, &to]);
        files.extend(names.lines().map(str::to_owned));
    }
    files.sort();
    files
}

/// The files on the Code tab.
async fn shown(s: &Setup, t: &Task) -> Vec<String> {
    let p = DiffParams {
        task_id: t.id.clone(),
        path: None,
        max_bytes: None,
    };
    let code = Code::new(s.st.clone(), s.wt.clone());
    let d = code.diff(&p).await.unwrap();
    d.files.into_iter().map(|f| f.path).collect()
}

/// More work on a task that is open again: its branch caught up, as `follow_up.rs` has it do.
async fn more(s: &Setup, t: &Task, file: &str) {
    set_intent(&s.st, &t.id, TaskIntent::Todo);
    s.wt.catch_up(&t.id).await.unwrap();
    let rec = s.st.query(|c| c.worktree_for_task(&t.id)).unwrap();
    commit_file(Path::new(&rec.unwrap().path), file, "more\n");
}

// Real Claude, 12/22: the verifier failed a reopened task for a file another task had changed.
#[tokio::test]
async fn a_reopened_task_is_not_blamed_for_what_landed_since() {
    let s = Setup::new();
    let before = head(&s);
    let a = s.work("a", "a.txt", "a\n").await;
    s.pass(&a).await;
    let landed = head(&s);
    let b = s.work("b", "b.txt", "b\n").await;
    s.pass(&b).await;
    let both = head(&s);

    more(&s, &a, "a2.txt").await;
    let expected = OwnWork {
        base: both,
        landed: vec![(before, landed)],
    };
    assert_eq!(own(&s, &a).await, expected);
    assert_eq!(judged(&s, &a).await, ["a.txt", "a2.txt"]);
    assert_eq!(shown(&s, &a).await, ["a2.txt"]);
    // Nor are B's commits put down to it.
    assert_eq!(s.wt.scan_commits(&a.id, None).await.unwrap(), 1);

    s.pass(&a).await;
    assert_eq!(s.on_main("a2.txt"), "more");
    assert_eq!(judged(&s, &a).await, ["a.txt", "a2.txt"]);
    assert_eq!(shown(&s, &a).await, ["a.txt", "a2.txt"]);
}

#[tokio::test]
async fn a_tree_that_caught_up_before_it_landed_shows_only_its_own_files() {
    let s = Setup::new();
    let a = s.work("a", "a.txt", "a\n").await;
    let b = s.work("b", "b.txt", "b\n").await;
    s.pass(&b).await;
    s.pass(&a).await;
    assert_eq!(s.on_main("a.txt"), "a");
    assert_eq!(shown(&s, &a).await, ["a.txt"]);
    assert_eq!(judged(&s, &a).await, ["a.txt"]);
    more(&s, &a, "a2.txt").await;
    assert_eq!(shown(&s, &a).await, ["a.txt", "a2.txt"]);
}

#[tokio::test]
async fn with_no_other_work_in_between_one_diff_shows_it_all() {
    let s = Setup::new();
    let before = head(&s);
    let a = s.work("a", "a.txt", "a\n").await;
    let whole = OwnWork {
        base: before,
        landed: Vec::new(),
    };
    assert_eq!(own(&s, &a).await, whole);
    s.pass(&a).await;
    assert_eq!(own(&s, &a).await, whole);
    more(&s, &a, "a2.txt").await;
    assert_eq!(own(&s, &a).await, whole);
}

#[tokio::test]
async fn a_landing_the_person_undid_is_not_one() {
    let s = Setup::new();
    let before = head(&s);
    let a = s.work("a", "a.txt", "a\n").await;
    s.pass(&a).await;
    sh_git(&s.ws, &["reset", "--hard", "--quiet", &before]);
    let own = own(&s, &a).await;
    assert_eq!((own.base, own.landed), (before, vec![]));
}

#[tokio::test]
async fn a_subtask_that_took_in_its_parents_branch_is_judged_by_its_own_work() {
    let s = Setup::new();
    let root = create(&s.st, json!({"title": "root"}));
    let mut subtasks = Vec::new();
    for file in ["a.txt", "b.txt"] {
        let t = create(&s.st, json!({"title": file, "parentId": root.id}));
        let w = s.wt.ensure(&t.id).await.unwrap();
        commit_file(Path::new(&w.path), file, "x\n");
        subtasks.push((t, w));
    }
    let (a, at) = &subtasks[0];
    for (t, _) in &subtasks {
        set_intent(&s.st, &t.id, TaskIntent::Done);
        assert!(s.wt.integrate(&root.id).await.unwrap().is_empty());
    }
    // Merged, and nothing came back from the parent's branch: as before.
    assert_eq!(own(&s, a).await.landed, []);
    assert_eq!(judged(&s, a).await, ["a.txt"]);

    let dir = Path::new(&at.path);
    sh_git(dir, &["merge", "--quiet", &s.wt.branch_of(&root.id)]);
    commit_file(dir, "a2.txt", "x\n");
    assert_eq!(judged(&s, a).await, ["a.txt", "a2.txt"]);
}

/// The person's `main` and origin's went apart. A task that changed nothing read as having
/// commits, and a PR was tried for it.
#[tokio::test]
async fn what_was_merged_on_origin_is_no_commit_of_a_task() {
    let s = Setup::new();
    let start = head(&s);
    commit_file(&s.ws, "theirs.txt", "x\n");
    let url = "git@github.com:acme/app.git";
    sh_git(&s.ws, &["remote", "add", "origin", url]);
    sh_git(&s.ws, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    sh_git(&s.ws, &["branch", "idle"]);
    sh_git(&s.ws, &["reset", "-q", "--hard", &start]);
    commit_file(&s.ws, "mine.txt", "x\n");
    assert!(!s.ship.has_commits(&s.ws, "idle", "main").await.unwrap());
    sh_git(&s.ws, &["switch", "-q", "idle"]);
    commit_file(&s.ws, "own.txt", "x\n");
    assert!(s.ship.has_commits(&s.ws, "idle", "main").await.unwrap());
}
