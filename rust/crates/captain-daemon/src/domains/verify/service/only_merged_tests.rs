use std::path::{Path, PathBuf};

use captain_core::{RunRole, TaskIntent};
use serde_json::json;

use super::super::tests::{intent, record, started, until};
use crate::testkit::{Harness, commit_file, sh_git};

const HEADING: &str = "## Checked before";

async fn create(h: &Harness, p: serde_json::Value) -> String {
    let out = h.ok("task.create", p).await;
    out["task"]["id"].as_str().unwrap().to_owned()
}

async fn place(h: &Harness, id: &str) -> PathBuf {
    PathBuf::from(h.domains.worktrees.ensure(id).await.unwrap().path)
}

async fn set(h: &Harness, id: &str, intent: &str) {
    let v = h.store.query(|c| c.task_get(id)).unwrap().task.task.version;
    h.ok(
        "task.update",
        json!({"id": id, "expectVersion": v, "patch": {"intent": intent}}),
    )
    .await;
}

/// The brief of a new check of `id`, and its run.
async fn check(h: &Harness, id: &str) -> (String, String) {
    set(h, id, "verify").await;
    let out = h.ok("task.verify", json!({"id": id})).await;
    let run = out["verifierRunId"].as_str().unwrap().to_owned();
    let brief = started(h)
        .into_iter()
        .rfind(|r| r.role == RunRole::Verifier);
    (brief.unwrap().brief, run)
}

/// A subtask that passed, met a conflict in `f.txt` when it was merged, and went back.
async fn conflicting(h: &Harness) -> (String, PathBuf, String) {
    let root = create(h, json!({"title": "root"})).await;
    let above = place(h, &root).await;
    let id = create(
        h,
        json!({"title": "part", "parentId": root, "brief": "do it", "acceptance": "1. a\n2. b"}),
    )
    .await;
    let at = place(h, &id).await;
    commit_file(&at, "f.txt", "ours\n");
    commit_file(&at, "page.txt", "long\n");
    commit_file(&above, "f.txt", "theirs\n");
    let (first, run) = check(h, &id).await;
    assert!(!first.contains(HEADING), "{first}");
    record(
        h,
        &run,
        &id,
        json!({"result": "pass", "passed": 2, "total": 2, "summary": "fine"}),
    )
    .await;
    until(|| intent(h, &id) == TaskIntent::Todo).await;
    until(|| {
        started(h)
            .iter()
            .any(|r| r.brief.contains("Conflicts in: f.txt"))
    })
    .await;
    (id, at, h.domains.worktrees.branch_of(&root))
}

fn solve(at: &Path, from: &str) {
    let take = format!("alias.take=!git merge -q {from} || true");
    sh_git(at, &["-c", &take, "take"]);
    std::fs::write(at.join("f.txt"), "ours\ntheirs\n").unwrap();
    sh_git(at, &["add", "f.txt"]);
    sh_git(at, &["commit", "-q", "--no-edit"]);
}

/// Real use, 12/25: two lines in conflict cost 13 minutes, the whole page was checked again.
#[tokio::test]
async fn after_a_conflict_only_the_merge_is_checked() {
    let h = Harness::new(true).await;
    let (id, at, from) = conflicting(&h).await;
    let told = started(&h).into_iter().rfind(|r| r.role == RunRole::Worker);
    let told = told.unwrap().brief;
    assert!(
        told.contains("do not go through the whole task again"),
        "{told}"
    );
    solve(&at, &from);
    let merge = sh_git(&at, &["rev-parse", "HEAD"]);
    let (brief, _) = check(&h, &id).await;
    for said in [
        "passed its check (2 of 2 criteria)",
        &format!("- Merge {merge}, with a conflict solved by hand in `f.txt`."),
        "held before the merge",
    ] {
        assert!(brief.contains(said), "{said}\n{brief}");
    }
    assert!(!brief.contains("`page.txt`"), "{brief}");
}

#[tokio::test]
async fn new_words_or_new_work_are_checked_whole() {
    let h = Harness::new(true).await;
    let (id, at, from) = conflicting(&h).await;
    solve(&at, &from);
    let patch = json!({"acceptance": "1. a\n2. c"});
    let v = h
        .store
        .query(|c| c.task_get(&id))
        .unwrap()
        .task
        .task
        .version;
    h.ok(
        "task.update",
        json!({"id": id, "expectVersion": v, "patch": patch}),
    )
    .await;
    assert!(!check(&h, &id).await.0.contains(HEADING));

    let h = Harness::new(true).await;
    let (id, at, from) = conflicting(&h).await;
    solve(&at, &from);
    for n in 0..4 {
        commit_file(&at, "more.txt", &format!("{n}\n"));
    }
    assert!(!check(&h, &id).await.0.contains(HEADING));

    let h = Harness::new(true).await;
    let (id, at, _) = conflicting(&h).await;
    commit_file(&at, "more.txt", "no merge\n");
    assert!(!check(&h, &id).await.0.contains(HEADING));
}
