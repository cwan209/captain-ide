use std::sync::Arc;

use captain_core::{AskKind, CreateAskParams, RunRole};
use serde_json::json;

use super::super::tests::{intent, record, task, until};
use super::*;
use crate::caller::Caller;
use crate::domain::{CallOptions, Domain as _};
use crate::testkit::{Harness, RunCall, settle};

/// A task in verify that no check knows about, as an agent's handover leaves it when the daemon
/// stops at once.
async fn handed_over(h: &Harness, id: &str, who: Option<&Caller>) {
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    let p = json!({"id": id, "expectVersion": v, "patch": {"intent": "verify"}});
    match who {
        Some(agent) => {
            let opts = CallOptions::default();
            h.call_as(agent, "task.update", p, opts).await.unwrap();
        }
        None => {
            h.ok("task.update", p).await;
        }
    }
    settle().await;
}

fn verifiers(h: &Harness) -> usize {
    let calls = h.runs.calls();
    let of = |c: &RunCall| matches!(c, RunCall::Start(r) if r.role == RunRole::Verifier);
    calls.iter().filter(|c| of(c)).count()
}

async fn restarted(h: &Harness) {
    Arc::clone(&h.domains.verify).start().await.unwrap();
    until(|| verifiers(h) > 0).await;
}

#[tokio::test]
async fn a_handover_the_last_daemon_never_got_to_is_verified_after_a_restart() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let (id, persons) = (task(&h).await, task(&h).await);
    let worker = h.agent(RunRole::Worker, Some(&id));
    Arc::clone(&h.domains.verify).stop().await;
    handed_over(&h, &id, Some(&worker)).await;
    // The person may be about to judge it themselves.
    handed_over(&h, &persons, None).await;
    assert_eq!(verifiers(&h), 0);

    let missed = h.domains.verify.missed_handovers(&HashMap::new());
    assert!(matches!(&missed[..], [Seen::HandedOver(t, _)] if *t == id));
    restarted(&h).await;
    assert_eq!(verifiers(&h), 1);
}

#[tokio::test]
async fn one_that_was_judged_or_asked_about_is_left_alone() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let (judged, asked) = (task(&h).await, task(&h).await);
    for id in [&judged, &asked] {
        let worker = h.agent(RunRole::Worker, Some(id));
        handed_over(&h, id, Some(&worker)).await;
    }
    until(|| verifiers(&h) == 2).await;
    let of = |id: &str| {
        let runs = h.store.query(captain_core::Core::runs_active).unwrap();
        let mut runs = runs.into_iter().map(|r| r.run);
        runs.find(|r| r.role == RunRole::Verifier && r.task_id.as_deref() == Some(id))
            .unwrap()
            .id
    };
    let fail = json!({"result": "fail", "passed": 0, "total": 1, "summary": "no"});
    record(&h, &of(&judged), &judged, fail).await;
    until(|| intent(&h, &judged) == TaskIntent::Todo).await;
    let p = CreateAskParams {
        kind: Some(AskKind::Stuck),
        route_to: Some("user".into()),
        task_id: Some(asked.clone()),
        body: "stuck".into(),
        ..CreateAskParams::default()
    };
    h.store
        .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        .unwrap();
    let missed = h.domains.verify.missed_handovers(&HashMap::new());
    assert!(missed.is_empty(), "{missed:?}");
}

#[tokio::test]
async fn a_check_that_failed_for_the_disk_is_taken_up_again() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    Arc::clone(&h.domains.verify).stop().await;
    let mine = task(&h).await;
    handed_over(&h, &mine, None).await;
    let e = CaptainError::new(captain_protocol::ErrorCode::Internal, "disk I/O error");
    let verify = &h.domains.verify;
    verify.not_checked(&mine, super::super::not_checked::Failed::ToStart, &e);
    assert!(verify.missed_handovers(&HashMap::new()).is_empty());

    let disk = crate::domains::disk::Disk::new(
        Arc::clone(&h.rt),
        Arc::clone(&h.store),
        Arc::clone(&h.domains.worktrees),
    );
    disk.close_owed_cards().unwrap();
    let missed = verify.missed_handovers(&HashMap::new());
    assert!(matches!(&missed[..], [Seen::HandedOver(t, _)] if *t == mine));
}

/// The verifier the harness started for `id`, and what a restart would find saved about it.
async fn under_check(h: &Harness, id: &str) -> (String, Saved) {
    let worker = h.agent(RunRole::Worker, Some(id));
    handed_over(h, id, Some(&worker)).await;
    let saved = || h.domains.verify.saved.get(id);
    until(|| saved().is_some_and(|s| !s.runs.is_empty())).await;
    let saved = saved().unwrap();
    (saved.runs[0].clone(), saved)
}

fn pass() -> serde_json::Value {
    json!({"result": "pass", "passed": 1, "total": 1, "summary": "ok"})
}

/// Exploratory R1.
#[tokio::test]
async fn a_verdict_that_comes_as_the_daemon_stops_is_left_to_the_next_one() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let id = task(&h).await;
    let (run, _) = under_check(&h, &id).await;
    h.rt.shutdown.cancel();
    record(&h, &run, &id, pass()).await;
    Arc::clone(&h.domains.verify).stop().await;
    let now = || intent(&h, &id);
    assert_eq!(now(), TaskIntent::Verify);
    let saved = h.domains.verify.saved.get(&id).expect("still noted");

    h.domains.verify.lock().in_flight.clear();
    h.domains.verify.recover_one(&id, saved).await.unwrap();
    assert_eq!(now(), TaskIntent::Done);
    assert!(h.domains.verify.saved.get(&id).is_none());
    assert_eq!(verifiers(&h), 1);
}

/// A verifier can answer before its start returned to the panel.
#[tokio::test]
async fn a_verdict_from_a_verifier_not_yet_noted_counts() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let id = task(&h).await;
    let (run, mut saved) = under_check(&h, &id).await;
    h.rt.shutdown.cancel();
    record(&h, &run, &id, pass()).await;
    saved.runs.clear();
    let answers = |s: &Saved| h.domains.verify.answers(&id, s).unwrap();
    assert_eq!(answers(&saved).0, std::slice::from_ref(&run));
    // Another verifier had not started, or the verdict is from an earlier panel.
    let mut two = saved.clone();
    two.models.push("other".into());
    assert!(answers(&two).0.is_empty());
    saved.seq = Some(h.domains.verify.log_head());
    assert!(answers(&saved).0.is_empty());
}

/// Load round 41: on a slow disk it was told that its check already had a verdict, and left.
#[tokio::test]
async fn a_verifier_without_its_seat_yet_is_told_to_try_again() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let id = task(&h).await;
    let (run, _) = under_check(&h, &id).await;
    let seats = |runs: Vec<String>, starting: bool| {
        let mut st = h.domains.verify.lock();
        let Some(super::super::Flight::Panel(p)) = st.in_flight.get_mut(&id) else {
            panic!("no panel");
        };
        p.runs = runs;
        p.starting = starting;
    };
    let p: super::super::RecordParams = serde_json::from_value(pass()).unwrap();
    let answer = || h.domains.verify.record_from_verifier(&run, &p);
    seats(Vec::new(), true);
    let e = answer().unwrap_err();
    assert!(e.body.hint.unwrap().contains("again in a few seconds"));
    seats(vec![run.clone()], false);
    answer().unwrap();
}

/// Its card says what to settle and to restart; the restart then did nothing about it (LD71, 12/24).
#[tokio::test]
async fn a_check_no_start_could_finish_is_tried_again_by_the_next() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let id = task(&h).await;
    h.domains.worktrees.ensure(&id).await.unwrap();
    let v = &h.domains.verify;
    Arc::clone(v).stop().await;
    handed_over(&h, &id, None).await;
    let open = || {
        let p = AskListParams {
            task_id: Some(id.clone()),
            state: Some(AskState::Open),
            ..AskListParams::default()
        };
        h.store.query(|c| c.ask_all(&p)).unwrap()
    };
    v.saved.set(
        &id,
        serde_json::from_value(json!({"panel": 1, "models": [], "runs": []})).unwrap(),
    );
    let away = h.dir.path().join("moved");
    std::fs::rename(&h.ws, &away).unwrap();
    // Twice: one card, not two.
    for _ in 0..2 {
        Arc::clone(v).recover(v.saved.load()).await;
        let cards = open();
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert!(cards[0].body.contains(CUT_SHORT), "{}", cards[0].body);
    }
    std::fs::rename(&away, &h.ws).unwrap();
    Arc::clone(v).recover(v.saved.load()).await;
    assert!(open().is_empty(), "{:?}", open());
    assert_eq!(verifiers(&h), 1);
}
