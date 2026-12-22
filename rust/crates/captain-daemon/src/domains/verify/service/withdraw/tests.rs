//! What happens to a check when its task moves on (exploratory X1 and X2, 12/22).

use captain_core::{RunRole, TaskIntent, VerdictResult};
use serde_json::json;

use super::super::tests::{config, intent, record, task, until};
use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, settle};

async fn set(h: &Harness, id: &str, to: &str) {
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    let p = json!({"id": id, "expectVersion": v, "patch": {"intent": to}});
    h.ok("task.update", p).await;
}

/// `id` is in verify with a verifier at work on it: that verifier.
async fn checking(h: &Harness, id: &str) -> String {
    set(h, id, "verify").await;
    let out = h.ok("task.verify", json!({"id": id})).await;
    out["verifierRunId"].as_str().unwrap().to_owned()
}

async fn child(h: &Harness, parent: &str) -> String {
    let p = json!({"title": "late", "brief": "b", "acceptance": "a", "parentId": parent});
    h.ok("task.create", p).await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn stopped(h: &Harness, run: &str) -> bool {
    h.runs.calls().contains(&RunCall::Stop(run.to_owned()))
}

fn dropped_notes(h: &Harness, id: &str) -> usize {
    let p = serde_json::from_value(json!({"id": id, "limit": 500})).unwrap();
    let page = h.store.query(|c| c.task_history(&p)).unwrap();
    page.items
        .iter()
        .filter(|i| i.text.contains("that check was dropped"))
        .count()
}

fn in_flight(h: &Harness, id: &str) -> bool {
    h.domains.verify.lock().in_flight.contains_key(id)
}

#[tokio::test]
async fn a_status_set_during_the_check_drops_it() {
    for to in ["todo", "blocked", "cancelled", "done"] {
        let h = Harness::new(true).await;
        let id = task(&h).await;
        let run = checking(&h, &id).await;
        set(&h, &id, to).await;
        until(|| stopped(&h, &run) && dropped_notes(&h, &id) == 1).await;
        assert!(stopped(&h, &run), "{to}");
        assert!(!in_flight(&h, &id), "{to}");
        assert_eq!(intent(&h, &id).as_str(), to);
        assert_eq!(dropped_notes(&h, &id), 1, "{to}");
        // It can be checked again at once.
        h.ok("task.verify", json!({"id": id})).await;
    }
}

/// The verdict is in and the daemon is stopping the verifier (seconds, for a real one) when the
/// status changes: nothing has been decided yet, so the person's word counts.
#[tokio::test]
async fn a_status_set_right_after_the_verdict_wins() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let run = checking(&h, &id).await;
    let v = json!({"result": "pass", "passed": 1, "total": 1, "summary": "ok"});
    let p = serde_json::from_value(v).unwrap();
    // No await between the two: the verdict's listener has not run when the status changes.
    h.domains.verify.record_from_verifier(&run, &p).unwrap();
    h.domains
        .verify
        .move_to(&id, |_, _| Ok(TaskIntent::Todo))
        .unwrap();
    until(|| !in_flight(&h, &id) && dropped_notes(&h, &id) == 1).await;
    settle().await;
    assert_eq!(intent(&h, &id), TaskIntent::Todo);
    assert_eq!(dropped_notes(&h, &id), 1);
}

/// The last step of a pass looks at the log itself, however late the change came.
#[tokio::test]
async fn a_pass_never_finishes_a_task_that_moved_or_has_open_work() {
    let h = Harness::new(true).await;
    let v = &h.domains.verify;
    let id = task(&h).await;
    set(&h, &id, "verify").await;
    let since = v.log_head();
    set(&h, &id, "todo").await;
    v.pass(&id, since, since).unwrap();
    assert_eq!(intent(&h, &id), TaskIntent::Todo);
    // Handed over again since: that is another check's to finish.
    set(&h, &id, "verify").await;
    v.pass(&id, since, since).unwrap();
    assert_eq!(intent(&h, &id), TaskIntent::Verify);

    let kid = child(&h, &id).await;
    assert_eq!(intent(&h, &id), TaskIntent::Todo);
    set(&h, &id, "verify").await;
    v.pass(&id, v.log_head(), v.log_head()).unwrap();
    assert_eq!(intent(&h, &id), TaskIntent::Todo, "its subtask is open");
    set(&h, &kid, "done").await;
    set(&h, &id, "verify").await;
    v.pass(&id, v.log_head(), v.log_head()).unwrap();
    assert_eq!(intent(&h, &id), TaskIntent::Done);
    // Added a moment after: core reopens the done task.
    child(&h, &id).await;
    assert_eq!(intent(&h, &id), TaskIntent::Todo);
}

#[tokio::test]
async fn a_subtask_added_during_the_check_drops_it() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let run = checking(&h, &id).await;
    child(&h, &id).await;
    until(|| stopped(&h, &run)).await;
    assert!(stopped(&h, &run));
    assert!(!in_flight(&h, &id));
    assert_eq!(intent(&h, &id), TaskIntent::Todo);
}

#[tokio::test]
async fn a_draft_subtask_does_not_disturb_the_check() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let run = checking(&h, &id).await;
    let p = json!({"title": "idea", "parentId": id, "phase": "draft"});
    h.ok("task.create", p).await;
    let v = json!({"result": "pass", "passed": 1, "total": 1, "summary": "ok"});
    record(&h, &run, &id, v).await;
    until(|| intent(&h, &id) == TaskIntent::Done).await;
    assert_eq!(intent(&h, &id), TaskIntent::Done);
}

/// The verify commands can run for minutes: a change then starts no verifier and records nothing.
#[tokio::test]
async fn a_status_set_during_the_commands_ends_the_check_there() {
    let h = Harness::new(true).await;
    config(&h, &json!({"verify": {"commands": ["sleep 1; exit 3"]}}));
    let id = task(&h).await;
    set(&h, &id, "verify").await;
    let verify = h.ok("task.verify", json!({"id": id}));
    let change = async {
        until(|| in_flight(&h, &id)).await;
        set(&h, &id, "blocked").await;
    };
    let (out, ()) = tokio::join!(verify, change);
    assert!(out["verdict"].is_null(), "{out}");
    let verdicts = h.store.query(|c| c.verdict_list(&id)).unwrap();
    assert!(verdicts.iter().all(|v| v.result != VerdictResult::Fail));
    assert!(verdicts.is_empty());
    assert_eq!(intent(&h, &id), TaskIntent::Blocked);
    assert!(!in_flight(&h, &id));
}

/// A worker kept on beside subtasks added while it worked hands over before they are done.
#[tokio::test]
async fn a_handover_with_open_subtasks_waits_for_them() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let id = task(&h).await;
    let worker = h.agent(RunRole::Worker, Some(&id));
    child(&h, &id).await;
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    let p = json!({"id": id, "expectVersion": v, "patch": {"intent": "verify"}});
    h.call_as(&worker, "task.update", p, CallOptions::default())
        .await
        .unwrap();
    until(|| intent(&h, &id) == TaskIntent::Todo).await;
    assert_eq!(intent(&h, &id), TaskIntent::Todo);
    assert!(!in_flight(&h, &id));
    // Nor is it nagged to hand over again when its turn ends.
    let run = worker.run.unwrap().id;
    let wh = &h.domains.worker_handover;
    wh.on_turn_ended(&run, "done").await.unwrap();
    assert!(
        !h.runs
            .calls()
            .iter()
            .any(|c| matches!(c, RunCall::Send(..)))
    );
}
