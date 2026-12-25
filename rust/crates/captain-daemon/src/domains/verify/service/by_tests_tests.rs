use std::path::Path;

use captain_core::{RunRole, TaskIntent};
use serde_json::{Value, json};

use super::super::proven::tests::{Seen, seen};
use super::super::tests::{intent, record, started, task, until};
use crate::domain::CallOptions;
use crate::testkit::{Harness, commit_file};

/// A main task with a subtask, whose worker committed a file.
async fn subtask() -> Seen {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let root = task(&h).await;
    let sub = h
        .ok(
            "task.create",
            json!({"title": "s", "brief": "do it", "acceptance": "1. it works", "parentId": root}),
        )
        .await["task"]["id"]
        .clone();
    let s = seen(h, sub.as_str().unwrap().to_owned()).await;
    commit_file(Path::new(&s.worker.cwd), "a.txt", "new\n");
    s
}

/// Its worker hands it over; `after` tells when the check is where the test wants it.
async fn hands_over(s: &Seen, after: impl FnMut() -> bool) {
    let worker = s.h.agent(RunRole::Worker, Some(&s.id));
    let v = s.h.ok("task.get", json!({"id": s.id})).await["task"]["version"].clone();
    s.h.call_as(
        &worker,
        "task.update",
        json!({"id": s.id, "expectVersion": v, "patch": {"intent": "verify"}}),
        CallOptions::default(),
    )
    .await
    .unwrap();
    until(after).await;
}

async fn set(s: &Seen, id: &str, patch: Value) {
    let v = s.h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    s.h.ok(
        "task.update",
        json!({"id": id, "expectVersion": v, "patch": patch}),
    )
    .await;
}

fn done(s: &Seen) -> bool {
    intent(&s.h, &s.id) == TaskIntent::Done
}

fn verdicts(s: &Seen) -> Vec<(String, String)> {
    let all = s.h.store.query(|c| c.verdict_list(&s.id)).unwrap();
    all.iter()
        .map(|v| (v.stage.as_str().to_owned(), v.summary.clone()))
        .collect()
}

#[tokio::test]
async fn tests_seen_to_pass_on_the_files_finish_a_subtask() {
    let s = subtask().await;
    s.runs("exit 1 # test", true, true, |_| ()).await;
    hands_over(&s, || done(&s)).await;
    assert!(started(&s.h).is_empty(), "no verifier");
    let said = "tests passed: `exit 1 # test`".to_owned();
    assert_eq!(verdicts(&s), [("commands".into(), said)], "not run again");
}

#[tokio::test]
async fn tests_whose_end_a_pipe_hid_are_run_by_quoll() {
    let s = subtask().await;
    s.runs("grep -q new a.txt # test | tail", true, false, |_| ())
        .await;
    // The commit after the tests is new too.
    commit_file(Path::new(&s.worker.cwd), "b.txt", "more\n");
    hands_over(&s, || done(&s)).await;
    assert!(started(&s.h).is_empty(), "no verifier");
}

#[tokio::test]
async fn tests_that_fail_for_quoll_bring_a_verifier_that_knows_it() {
    let s = subtask().await;
    s.runs("echo broken; exit 1 # test | tail", true, false, |_| ())
        .await;
    hands_over(&s, || !started(&s.h).is_empty()).await;
    assert!(!done(&s));
    let brief = started(&s.h)[0].brief.clone();
    assert!(
        brief.contains("- `echo broken; exit 1 # test`: failed, 0 s"),
        "{brief}"
    );
    assert!(brief.contains("  broken\n"), "{brief}");
}

#[tokio::test]
async fn a_run_without_a_test_brings_a_verifier() {
    let s = subtask().await;
    let line = "echo 'test result: ok. 0 passed; 0 failed' # | tail";
    s.runs(line, true, false, |_| ()).await;
    hands_over(&s, || !started(&s.h).is_empty()).await;
    assert!(!done(&s));
}

#[tokio::test]
async fn without_tests_or_with_uncommitted_work_a_verifier_looks() {
    let s = subtask().await;
    s.runs("true # lint", true, true, |_| ()).await;
    hands_over(&s, || !started(&s.h).is_empty()).await;

    let s = subtask().await;
    std::fs::write(Path::new(&s.worker.cwd).join("left.txt"), "x").unwrap();
    s.runs("true # test", true, true, |_| ()).await;
    hands_over(&s, || !started(&s.h).is_empty()).await;
}

#[tokio::test]
async fn one_marked_for_its_own_check_gets_it_and_so_does_one_somebody_asks_for() {
    let s = subtask().await;
    s.runs("true # test", true, true, |_| ()).await;
    set(&s, &s.id, json!({"verify": "own"})).await;
    hands_over(&s, || !started(&s.h).is_empty()).await;

    let s = subtask().await;
    s.runs("true # test", true, true, |_| ()).await;
    s.h.ok("task.verify", json!({"id": s.id})).await;
    assert_eq!(started(&s.h).len(), 1);
}

#[tokio::test]
async fn what_a_verifier_sent_back_is_for_a_verifier_to_see_again() {
    let s = subtask().await;
    hands_over(&s, || !started(&s.h).is_empty()).await;
    let runs = s.h.store.query(|c| {
        c.run_list(&captain_core::domains::runs::RunListParams {
            task_id: Some(s.id.clone()),
            ..Default::default()
        })
    });
    let verifier = runs
        .unwrap()
        .items
        .into_iter()
        .find(|r| r.role == RunRole::Verifier);
    let fail = json!({"result": "fail", "passed": 0, "total": 1, "summary": "1. [fail] no"});
    record(&s.h, &verifier.unwrap().id, &s.id, fail).await;
    until(|| intent(&s.h, &s.id) == TaskIntent::Todo).await;
    s.runs("true # test", true, true, |_| ()).await;
    hands_over(&s, || started(&s.h).len() == 2).await;
}

#[tokio::test]
async fn a_part_is_finished_once_its_subtasks_are() {
    let s = subtask().await;
    let under = json!({"title": "leaf", "brief": "b", "acceptance": "1. a", "parentId": s.id});
    let leaf = s.h.ok("task.create", under).await["task"]["id"].clone();
    set(&s, leaf.as_str().unwrap(), json!({"intent": "done"})).await;
    hands_over(&s, || done(&s)).await;
    assert!(started(&s.h).is_empty());
    assert_eq!(verdicts(&s), []);
}

/// The suite failed, then the one test the worker wrote passed: that one was run again, and the
/// subtask was done.
#[tokio::test]
async fn a_narrow_test_does_not_outweigh_a_suite_that_failed_on_the_same_files() {
    let s = subtask().await;
    s.runs("exit 1 # test all", false, true, |_| ()).await;
    s.runs("true # test one", true, true, |_| ()).await;
    hands_over(&s, || done(&s) || !started(&s.h).is_empty()).await;
    assert!(!done(&s), "{:?}", verdicts(&s));
    let brief = started(&s.h)[0].brief.clone();
    assert!(brief.contains("- `exit 1 # test all`: failed"), "{brief}");
}

/// Its worker did the work itself after the subtask it had split off was dropped.
#[tokio::test]
async fn a_subtask_whose_own_subtasks_were_all_cancelled_shows_its_own_tests() {
    let s = subtask().await;
    let under = json!({"title": "leaf", "brief": "b", "acceptance": "1. a", "parentId": s.id});
    let leaf = s.h.ok("task.create", under).await["task"]["id"].clone();
    set(&s, leaf.as_str().unwrap(), json!({"intent": "cancelled"})).await;
    hands_over(&s, || done(&s) || !started(&s.h).is_empty()).await;
    assert!(!done(&s), "nobody looked at its work");
}
