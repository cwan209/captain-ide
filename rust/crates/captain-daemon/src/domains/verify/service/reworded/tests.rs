//! A task's text changes while it is checked (exploratory V2, 12/22).

use captain_core::domains::tasks::{TaskPatch, UpdateParams};
use captain_core::{TaskIntent, VerdictResult};
use serde_json::{Value, json};

use super::super::super::in_flight::Saved;
use super::super::tests::{config, intent, record, started, task, until};
use crate::testkit::{Harness, RunCall, settle};

async fn change(h: &Harness, id: &str, patch: Value) {
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    let p = json!({"id": id, "expectVersion": v, "patch": patch});
    h.ok("task.update", p).await;
}

async fn checking(h: &Harness, id: &str) -> String {
    change(h, id, json!({"intent": "verify"})).await;
    let out = h.ok("task.verify", json!({"id": id})).await;
    out["verifierRunId"].as_str().unwrap().to_owned()
}

/// The check of `id` under way: its newest verifier.
fn verifier(h: &Harness, id: &str) -> Option<String> {
    use super::super::Flight;
    match h.domains.verify.lock().in_flight.get(id) {
        Some(Flight::Panel(p)) if !p.starting => p.runs.last().cloned(),
        _ => None,
    }
}

fn notes(h: &Harness, id: &str, text: &str) -> usize {
    let p = serde_json::from_value(json!({"id": id, "limit": 500})).unwrap();
    let page = h.store.query(|c| c.task_history(&p)).unwrap();
    page.items.iter().filter(|i| i.text.contains(text)).count()
}

fn pass() -> Value {
    json!({"result": "pass", "passed": 1, "total": 1, "summary": "ok"})
}

async fn next_verifier(h: &Harness, id: &str, last: &str) -> String {
    until(|| verifier(h, id).is_some_and(|r| r != last)).await;
    let run = verifier(h, id).unwrap();
    assert_ne!(run, last);
    run
}

#[tokio::test]
async fn new_criteria_or_a_new_brief_start_the_check_over() {
    for (field, text) in [
        ("acceptance", "1. it also works offline"),
        ("brief", "do it, and offline too"),
    ] {
        let h = Harness::new(true).await;
        let id = task(&h).await;
        let first = checking(&h, &id).await;
        change(&h, &id, json!({field: text})).await;
        let second = next_verifier(&h, &id, &first).await;
        assert!(h.runs.calls().contains(&RunCall::Stop(first)), "{field}");
        assert_eq!(intent(&h, &id), TaskIntent::Verify, "{field}");
        let runs = started(&h);
        assert_eq!(runs.len(), 2, "{field}");
        assert!(!runs[0].brief.contains(text), "{field}");
        assert!(runs[1].brief.contains(text), "{field}");
        assert_eq!(runs[0].model, runs[1].model);
        assert_eq!(notes(&h, &id, "it is verified again"), 1, "{field}");

        record(&h, &second, &id, pass()).await;
        until(|| intent(&h, &id) == TaskIntent::Done).await;
        assert_eq!(intent(&h, &id), TaskIntent::Done, "{field}");
    }
}

/// The verdict is in when the criteria change: neither a pass nor a fail on the old ones counts.
#[tokio::test]
async fn a_verdict_on_the_old_text_is_not_acted_on() {
    for result in ["pass", "fail"] {
        let h = Harness::new(true).await;
        let id = task(&h).await;
        let first = checking(&h, &id).await;
        let v = json!({"result": result, "passed": 1, "total": 1, "summary": "s"});
        let p = serde_json::from_value(v).unwrap();
        // No await between the two: the verdict's listener has not run when the text changes.
        h.domains.verify.record_from_verifier(&first, &p).unwrap();
        h.store
            .command_as("user", |c, ctx| {
                let t = c.task_get(&id)?.task.task;
                let p = UpdateParams {
                    id: t.id,
                    expect_version: t.version,
                    patch: TaskPatch {
                        acceptance: Some("1. something else".into()),
                        ..TaskPatch::default()
                    },
                };
                c.task_update(ctx, &p)
            })
            .unwrap();
        next_verifier(&h, &id, &first).await;
        assert_eq!(intent(&h, &id), TaskIntent::Verify, "{result}");
        assert_eq!(started(&h).len(), 2, "{result}");
    }
}

/// The last step of a pass looks at the log itself, however late the change came.
#[tokio::test]
async fn a_pass_on_the_old_text_never_finishes_the_task() {
    let h = Harness::new(true).await;
    let v = &h.domains.verify;
    let id = task(&h).await;
    change(&h, &id, json!({"intent": "verify"})).await;
    let since = v.log_head();
    change(&h, &id, json!({"title": "another name"})).await;
    change(&h, &id, json!({"acceptance": "1. more"})).await;
    assert!(!v.pass(&id, since, since).unwrap());
    assert_eq!(intent(&h, &id), TaskIntent::Verify);
    assert!(v.pass(&id, since, v.log_head()).unwrap());
    assert_eq!(intent(&h, &id), TaskIntent::Done);
}

#[tokio::test]
async fn a_new_title_does_not_disturb_the_check() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let run = checking(&h, &id).await;
    change(&h, &id, json!({"title": "another name"})).await;
    settle().await;
    record(&h, &run, &id, pass()).await;
    until(|| intent(&h, &id) == TaskIntent::Done).await;
    assert_eq!(intent(&h, &id), TaskIntent::Done);
    assert_eq!(started(&h).len(), 1);
}

/// Taken back to be worked on, with new criteria: not checked again before it is handed over.
#[tokio::test]
async fn a_status_change_goes_before_a_new_text() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let run = checking(&h, &id).await;
    let patch = json!({"intent": "todo", "acceptance": "1. more"});
    change(&h, &id, patch).await;
    until(|| h.runs.calls().contains(&RunCall::Stop(run.clone()))).await;
    settle().await;
    assert_eq!(intent(&h, &id), TaskIntent::Todo);
    assert_eq!(started(&h).len(), 1);
    assert!(!h.domains.verify.is_checking(&id));
}

/// The verify commands do not depend on the text: the verifier gets the new one after them.
#[tokio::test]
async fn criteria_changed_during_the_commands_reach_the_verifier() {
    let h = Harness::new(true).await;
    config(&h, &json!({"verify": {"commands": ["sleep 1"]}}));
    let id = task(&h).await;
    change(&h, &id, json!({"intent": "verify"})).await;
    let verify = h.ok("task.verify", json!({"id": id}));
    let edit = async {
        until(|| h.domains.verify.is_checking(&id)).await;
        change(&h, &id, json!({"acceptance": "1. it also works offline"})).await;
    };
    let (out, ()) = tokio::join!(verify, edit);
    let runs = started(&h);
    assert_eq!(runs.len(), 1);
    assert!(runs[0].brief.contains("it also works offline"));
    let run = out["verifierRunId"].as_str().unwrap();
    record(&h, run, &id, pass()).await;
    until(|| intent(&h, &id) == TaskIntent::Done).await;
    assert_eq!(intent(&h, &id), TaskIntent::Done);
}

/// The last daemon stopped between the change and the new check.
#[tokio::test]
async fn a_restart_does_not_judge_a_verdict_on_the_old_text() {
    let h = Harness::new(true).await;
    let v = &h.domains.verify;
    let id = task(&h).await;
    let first = checking(&h, &id).await;
    let saved: Saved = v.saved.get(&id).unwrap();
    assert!(saved.worded.is_some());
    let p = serde_json::from_value(pass()).unwrap();
    v.record_from_verifier(&first, &p).unwrap();
    // Nothing of it was acted on: no await since the verdict.
    v.lock().in_flight.clear();
    change(&h, &id, json!({"acceptance": "1. more"})).await;
    v.recover_one(&id, saved).await.unwrap();
    next_verifier(&h, &id, &first).await;
    assert_eq!(intent(&h, &id), TaskIntent::Verify);
    let verdicts = h.store.query(|c| c.verdict_list(&id)).unwrap();
    assert!(verdicts.iter().any(|v| v.result == VerdictResult::Pass));
}
