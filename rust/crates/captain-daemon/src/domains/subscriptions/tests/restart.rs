//! Subscriptions across a restart, and cards that must not silence each other.

use std::time::Duration;

use captain_core::{RunRole, Task};
use serde_json::json;

use super::{H, change, ci_failed, live_run, wait};
use crate::testkit::create;

#[tokio::test(start_paused = true)]
async fn news_not_sent_before_a_restart_is_sent_once_after_it() {
    let h = H::new().await;
    let t = create(&h.store, json!({"title": "fix", "noRepo": true}));
    let worker = live_run(&h.store, Some(&t.id), RunRole::Worker);
    let head = format!("captain/{}", t.id);
    h.observe(
        &[("acme/app#12", json!({"state": "OPEN"}))],
        &[("acme/app#12", ci_failed(&head))],
    );
    // Routed, and waiting for its message.
    tokio::time::sleep(Duration::from_millis(10)).await;
    let h = h.restart().await;
    wait().await;
    let sends = h.sends();
    assert_eq!(sends.len(), 1, "{sends:?}");
    assert_eq!(sends[0].0, worker.id);
    assert!(sends[0].1.contains("CI failed on abc"));
    let h = h.restart().await;
    wait().await;
    assert!(h.sends().is_empty(), "{:?}", h.sends());
}

#[tokio::test(start_paused = true)]
async fn changes_recorded_but_not_routed_before_a_restart_are_routed_after_it() {
    let h = H::new().await;
    h.watch(json!({"source": "gh", "match": {"kind": {"eq": "pr.approved"}}, "actions": [{"do": "ask_user"}]}));
    let t = create(&h.store, json!({"title": "fix", "noRepo": true}));
    live_run(&h.store, Some(&t.id), RunRole::Worker);
    let head = format!("captain/{}", t.id);
    wait().await;
    for d in h.watch.domains() {
        d.stop().await;
    }
    let other = "acme/app#13";
    h.observe(
        &[
            ("acme/app#12", json!({"state": "OPEN"})),
            (other, json!({"state": "OPEN"})),
        ],
        &[
            ("acme/app#12", ci_failed(&head)),
            (
                other,
                change("pr.approved", "approved@1", "approved", json!({})),
            ),
        ],
    );
    let h = h.restart().await;
    wait().await;
    assert_eq!(h.sends().len(), 1, "{:?}", h.sends());
    assert_eq!(h.open_asks().len(), 1);
    let h = h.restart().await;
    wait().await;
    assert!(h.sends().is_empty(), "{:?}", h.sends());
    assert_eq!(h.open_asks().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_task_watching_every_pr_does_not_silence_the_persons_own_cards() {
    let h = H::new().await;
    let ci = json!({"eq": "pr.ci_failed"});
    h.watch(json!({"source": "gh", "match": {"kind": ci}, "actions": [{"do": "ask_user"}]}));
    let t = create(&h.store, json!({"title": "watcher", "noRepo": true}));
    let worker = live_run(&h.store, Some(&t.id), RunRole::Worker);
    h.watch(json!({"taskId": t.id, "match": {"kind": ci}, "actions": [{"do": "wake_run"}]}));
    // Named, but only to take a note of it.
    h.watch(json!({"taskId": t.id, "match": {"itemKey": {"eq": "acme/app#12"}}, "actions": [{"do": "notify"}]}));
    let open = json!({"state": "OPEN"});
    h.observe(
        &[("acme/app#12", open.clone())],
        &[("acme/app#12", ci_failed("feature"))],
    );
    wait().await;
    assert_eq!(h.open_asks().len(), 1);
    // The task hears what it asked to hear.
    assert_eq!(h.sends().len(), 1);
    assert_eq!(h.sends()[0].0, worker.id);
    // One that names the PR and is woken for it takes it over.
    h.watch(json!({"taskId": t.id, "match": {"itemKey": {"eq": "acme/app#13"}}, "actions": [{"do": "wake_run"}]}));
    h.observe(
        &[("acme/app#12", open.clone()), ("acme/app#13", open)],
        &[("acme/app#13", ci_failed("feature"))],
    );
    wait().await;
    assert_eq!(h.open_asks().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_deleted_task_does_not_stop_the_others_from_being_escalated() {
    let h = H::new().await;
    let tasks: Vec<Task> = (0..6)
        .map(|n| create(&h.store, json!({"title": format!("t{n}"), "noRepo": true})))
        .collect();
    let numbers = 20..26;
    let keys: Vec<String> = numbers.map(|n| format!("acme/app#{n}")).collect();
    for (t, key) in tasks.iter().zip(&keys) {
        live_run(&h.store, Some(&t.id), RunRole::Worker);
        h.watch(json!({"taskId": t.id, "match": {"itemKey": {"eq": key}}, "actions": [{"do": "wake_run"}]}));
        h.observe(
            &[(key, json!({"state": "OPEN"}))],
            &[(key, ci_failed("feature"))],
        );
    }
    wait().await;
    assert_eq!(h.sends().len(), 6);
    for t in &tasks[..3] {
        let runs = h
            .store
            .query(|c| {
                c.run_list(&captain_core::RunListParams {
                    task_id: Some(t.id.clone()),
                    ..Default::default()
                })
            })
            .unwrap();
        for r in runs.items {
            let p = captain_core::domains::runs::TransitionParams {
                id: r.id,
                to: captain_core::RunState::Killed,
                confidence: captain_core::Confidence::Certain,
                signal: None,
                exit_code: None,
            };
            h.store
                .command_as("system", |c, ctx| c.run_transition(ctx, &p))
                .unwrap();
        }
        h.ok("task.delete", json!({"id": t.id})).await;
    }
    h.rt.clock.advance(5_000);
    tokio::time::sleep(Duration::from_millis(600)).await;
    wait().await;
    let asks = h.open_asks();
    assert_eq!(asks.len(), 3, "{asks:?}");
    assert!(
        asks.iter()
            .all(|a| a.body.contains("shows no sign of handling it"))
    );
}

/// Restarted twice in a row, an agent that had not begun again is replaced by a run that carries on
/// the one before it. The person read "nobody is on it" about an agent at work.
#[tokio::test(start_paused = true)]
async fn news_for_a_run_that_never_began_reaches_the_one_in_its_place() {
    let h = H::new().await;
    let t = create(&h.store, json!({"title": "fix", "noRepo": true}));
    let never = live_run(&h.store, Some(&t.id), RunRole::Worker);
    let head = format!("captain/{}", t.id);
    h.observe(
        &[("acme/app#12", json!({"state": "OPEN"}))],
        &[("acme/app#12", ci_failed(&head))],
    );
    tokio::time::sleep(Duration::from_millis(10)).await;
    let p = captain_core::domains::runs::TransitionParams {
        id: never.id,
        to: captain_core::RunState::Killed,
        confidence: captain_core::Confidence::Certain,
        signal: None,
        exit_code: None,
    };
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap();
    let up = live_run(&h.store, Some(&t.id), RunRole::Worker);
    let h = h.restart().await;
    wait().await;
    let sends = h.sends();
    assert_eq!(sends.len(), 1, "{sends:?}");
    assert_eq!(sends[0].0, up.id);
    assert!(h.open_asks().is_empty(), "{:?}", h.open_asks());
}
