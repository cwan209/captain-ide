#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Which finished trees are read for lessons, and what the model gets to read.

use captain_core::domains::captain::AddMessageParams;
use captain_core::domains::lessons::{MAX_TRIES, ProposeParams};
use captain_core::domains::runs::CreateRunParams;
use captain_core::domains::tasks::{LogParams, TaskCreateParams, TaskPatch, UpdateParams};
use captain_core::domains::verdicts::RecordVerdictParams;
use captain_core::{Core, Ctx, TaskIntent};
use serde_json::{Value, from_value, json};

/// `min` minutes into the test's hour.
fn at(min: u32) -> String {
    format!("2026-12-24T02:{min:02}:00.000Z")
}

fn ctx(min: u32) -> Ctx {
    Ctx::new("user", at(min))
}

fn create(c: &mut Core, title: &str, parent: Option<&str>) -> String {
    let p: Value = json!({
        "title": title, "parentId": parent, "phase": "approved", "brief": "b", "acceptance": "a"
    });
    let p: TaskCreateParams = from_value(p).unwrap();
    c.task_create(&ctx(0), &p).unwrap().result.task.id
}

fn set(c: &mut Core, min: u32, id: &str, intent: TaskIntent) {
    let p = UpdateParams {
        id: id.into(),
        expect_version: c.task_get(id).unwrap().task.task.version,
        patch: TaskPatch {
            intent: Some(intent),
            ..TaskPatch::default()
        },
    };
    c.task_update(&ctx(min), &p).unwrap();
}

fn unread(c: &Core, settled: u32) -> Vec<String> {
    let all = c.lesson_unread(&at(settled)).unwrap();
    all.into_iter().map(|t| t.id).collect()
}

fn read(c: &mut Core, id: &str, min: u32) {
    let p = ProposeParams {
        task_id: id.into(),
        repo: "osteria".into(),
        read_at: at(min),
        lessons: Vec::new(),
    };
    c.lesson_propose(&ctx(min), &p).unwrap();
}

fn failed_check(c: &mut Core, min: u32, id: &str) {
    let p: RecordVerdictParams = from_value(json!({
        "taskId": id, "runId": null, "verifierRunId": null, "stage": "verifier",
        "result": "fail", "passed": 1, "total": 2,
        "summary": "- [pass] adds up\n- [fail] deploy.md misses the list"
    }))
    .unwrap();
    c.verdict_record(&ctx(min), &p).unwrap();
}

#[test]
fn a_finished_tree_is_read_once_until_it_changes() {
    let mut c = Core::open_in_memory().unwrap();
    let root = create(&mut c, "High chairs", None);
    let kid = create(&mut c, "Form", Some(&root));
    assert!(unread(&c, 59).is_empty(), "still open");
    set(&mut c, 1, &kid, TaskIntent::Done);
    set(&mut c, 2, &root, TaskIntent::Done);
    assert!(unread(&c, 1).is_empty(), "not settled");
    assert_eq!(
        unread(&c, 7),
        std::slice::from_ref(&root),
        "trees, not subtasks"
    );
    read(&mut c, &root, 7);
    assert!(unread(&c, 59).is_empty());
    set(&mut c, 8, &root, TaskIntent::Todo);
    set(&mut c, 9, &root, TaskIntent::Done);
    assert_eq!(
        unread(&c, 59),
        std::slice::from_ref(&root),
        "reopened and done again"
    );
    c.lesson_pass_over(&ctx(10)).unwrap();
    assert!(unread(&c, 59).is_empty(), "finished while lessons were off");
}

#[test]
fn a_tree_that_cannot_be_read_is_given_up() {
    let mut c = Core::open_in_memory().unwrap();
    let root = create(&mut c, "High chairs", None);
    set(&mut c, 1, &root, TaskIntent::Done);
    for n in 1..=MAX_TRIES {
        assert_eq!(unread(&c, 59).len(), 1);
        let over = c.lesson_read_failed(&ctx(20), &root).unwrap().result;
        assert_eq!(over, n == MAX_TRIES);
    }
    assert!(unread(&c, 59).is_empty());
}

#[test]
fn the_record_tells_what_went_wrong_and_what_the_person_said() {
    let mut c = Core::open_in_memory().unwrap();
    let root = create(&mut c, "High chairs", None);
    let kid = create(&mut c, "Form", Some(&root));
    for text in [
        "Read the form",
        "PR attached (opened by Quoll): https://x/1",
        "Pushed quoll/form-1a2b; it already has a PR: https://x/1",
    ] {
        let p = LogParams {
            id: kid.clone(),
            kind: "note".into(),
            text: text.into(),
        };
        c.task_log(&ctx(1), &p).unwrap();
    }
    assert!(!c.lesson_record(&root).unwrap().telling, "all went well");
    failed_check(&mut c, 2, &kid);
    let r = c.lesson_record(&root).unwrap();
    assert!(r.telling);
    assert!(r.text.contains("Read the form") && r.text.contains("deploy.md misses"));
    assert_eq!(r.fresh, None, "read for the first time");
    assert!(!r.text.contains("adds up") && !r.text.contains("PR attached"));
    assert!(!r.text.contains("Pushed"));
    read(&mut c, &root, 3);
    let again = c.lesson_record(&root).unwrap();
    assert!(!again.telling, "nothing since it was read");
    assert!(again.text.contains("deploy.md misses"), "still the whole");
    assert_eq!(again.fresh.as_deref(), Some(""));
    failed_check(&mut c, 4, &root);
    let more = c.lesson_record(&root).unwrap();
    assert!(more.telling);
    let fresh = more.fresh.unwrap();
    assert_eq!(fresh.matches("deploy.md misses").count(), 1);
    assert!(!fresh.contains("Read the form"));
}

#[test]
fn chat_counts_while_the_tree_was_worked_on() {
    let mut c = Core::open_in_memory().unwrap();
    let run: CreateRunParams = from_value(json!({
        "taskId": null, "role": "captain", "adapter": "claude-code", "model": "sonnet",
        "effort": null, "sessionRef": null, "cwd": "/w", "logPath": "/l", "runToken": "0123456789abcdef0123456789abcdef"
    }))
    .unwrap();
    let run_id = c.run_create(&ctx(0), &run).unwrap().result.run.run.id;
    let say = |c: &mut Core, min: u32, text: &str| {
        let p: AddMessageParams = from_value(json!({
            "runId": run_id, "turnId": "t", "origin": "user", "kind": "user_text", "body": text
        }))
        .unwrap();
        c.captain_add_message(&ctx(min), &p).unwrap();
    };
    let root = create(&mut c, "High chairs", None);
    set(&mut c, 5, &root, TaskIntent::Done);
    say(&mut c, 9, "What is the weather?");
    assert!(
        !c.lesson_record(&root).unwrap().telling,
        "after it was done"
    );
    say(&mut c, 3, "Prices always with A$");
    say(&mut c, 4, "Thanks 谢谢");
    let r = c.lesson_record(&root).unwrap();
    assert!(r.telling);
    assert!(r.text.ends_with("- Prices always with A$\n- Thanks 谢谢"));
}
