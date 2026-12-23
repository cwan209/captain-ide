use captain_core::{AskKind, Run, RunRole, RunState};
use serde_json::json;

use super::super::tests::{asks, started, task, until};
use crate::run_control::RunChanged;
use crate::testkit::{Harness, settle};

/// The newest verifier's process ends: by itself (`Exited`), or because the person stopped it.
async fn ends(h: &Harness, n: usize, state: RunState) {
    until(|| started(h).len() == n).await;
    let run = h
        .store
        .query(captain_core::Core::runs_active)
        .unwrap()
        .into_iter()
        .map(|r| r.run)
        .rfind(|r| r.role == RunRole::Verifier)
        .unwrap();
    h.rt.bus.emit(&RunChanged(Run { state, ..run }));
    settle().await;
}

#[tokio::test]
async fn one_that_died_is_tried_again_after_pauses_before_the_person_hears_of_it() {
    let h = Harness::with_vars(&[("CAPTAIN_TEST_VERIFY_PAUSE_MS", "50")]).await;
    let id = task(&h).await;
    h.ok("task.verify", json!({"id": id})).await;
    for n in 1..=3 {
        ends(&h, n, RunState::Exited).await;
        // Not at once: between the pause and the next try there is a moment with neither, and on a
        // busy machine the 50 ms are over by now.
        until(|| h.domains.verify.is_checking(&id)).await;
        assert!(asks(&h, &id).is_empty(), "try {n}");
    }
    ends(&h, 4, RunState::Exited).await;
    until(|| !asks(&h, &id).is_empty()).await;
    let a = asks(&h, &id);
    assert_eq!((a.len(), a[0].kind), (1, AskKind::Stuck));
    assert_eq!(started(&h).len(), 4);
}

#[tokio::test]
async fn one_the_person_stopped_is_not_started_after_a_pause() {
    let h = Harness::with_vars(&[("CAPTAIN_TEST_VERIFY_PAUSE_MS", "50")]).await;
    let id = task(&h).await;
    h.ok("task.verify", json!({"id": id})).await;
    ends(&h, 1, RunState::Killed).await;
    ends(&h, 2, RunState::Killed).await;
    until(|| !asks(&h, &id).is_empty()).await;
    assert_eq!(started(&h).len(), 2);
}

/// Its end was told before it had its seat in the panel: nobody waited for it any more.
#[tokio::test]
async fn one_that_died_while_it_was_started_is_noticed() {
    let h = Harness::with_vars(&[("CAPTAIN_TEST_VERIFY_PAUSE_MS", "50")]).await;
    let id = task(&h).await;
    h.runs
        .die_at_once
        .store(true, std::sync::atomic::Ordering::Relaxed);
    h.ok("task.verify", json!({"id": id})).await;
    until(|| !asks(&h, &id).is_empty()).await;
    assert_eq!(started(&h).len(), 4);
    assert!(!h.domains.verify.is_checking(&id));
}
