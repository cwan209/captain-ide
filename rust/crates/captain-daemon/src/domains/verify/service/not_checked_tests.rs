use captain_core::{Ask, AskState, RunRole};
use serde_json::json;

use super::super::tests::{config, intent, task, until};
use crate::domain::CallOptions;
use crate::testkit::Harness;
use captain_core::TaskIntent;

fn open(h: &Harness, id: &str) -> Vec<Ask> {
    let mut all = h
        .store
        .query(|c| {
            c.ask_list(&captain_core::AskListParams {
                task_id: Some(id.to_owned()),
                ..captain_core::AskListParams::default()
            })
        })
        .unwrap()
        .items;
    all.retain(|a| a.state == AskState::Open);
    all
}

async fn hand_over(h: &Harness, id: &str) {
    let worker = h.agent(RunRole::Worker, Some(id));
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    h.call_as(
        &worker,
        "task.update",
        json!({"id": id, "expectVersion": v, "patch": {"intent": "verify"}}),
        CallOptions::default(),
    )
    .await
    .unwrap();
}

/// G8 b: the repository's directory was moved away before the worker handed its task over.
#[tokio::test]
async fn a_check_that_cannot_start_is_one_card_until_it_starts() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let id = task(&h).await;
    h.domains.worktrees.ensure(&id).await.unwrap();
    let away = h.dir.path().join("moved");
    std::fs::rename(&h.ws, &away).unwrap();
    hand_over(&h, &id).await;
    until(|| !open(&h, &id).is_empty()).await;
    let cards = open(&h, &id);
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(cards[0].route_to, "user");
    assert!(cards[0].is_for(captain_protocol::AskReason::NotChecked));
    let body = &cards[0].body;
    assert!(
        body.starts_with("Captain could not verify \"t\": "),
        "{body}"
    );
    assert!(body.contains("capi task verify"), "{body}");
    assert!(body.contains(" is not there."), "{body}");

    // Still broken: the same card, not a second one.
    let verify = &h.domains.verify;
    verify.verify_or_tell(&id, "test").await.unwrap_err();
    assert_eq!(open(&h, &id).len(), 1);

    std::fs::rename(&away, &h.ws).unwrap();
    h.ok("task.verify", json!({"id": id})).await;
    assert!(verify.is_checking(&id));
    assert!(
        open(&h, &id).is_empty(),
        "the check is on: {:?}",
        open(&h, &id)
    );
    assert_eq!(intent(&h, &id), TaskIntent::Verify);
}

/// One file corrected, and every check that waited for it had to be started by hand (LD76).
#[tokio::test]
async fn a_check_the_settings_were_in_the_way_of_runs_once_they_are_right() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let id = task(&h).await;
    h.domains.worktrees.ensure(&id).await.unwrap();
    config(&h, &json!({"verify": {"commands": "true"}}));
    hand_over(&h, &id).await;
    until(|| !open(&h, &id).is_empty()).await;
    let verify = &h.domains.verify;
    verify.check_with_settings().await;
    assert_eq!(open(&h, &id).len(), 1, "still wrong: the card stays");

    config(&h, &json!({"verify": {"commands": ["true"]}}));
    verify.check_with_settings().await;
    assert!(open(&h, &id).is_empty(), "{:?}", open(&h, &id));
    assert!(verify.is_checking(&id));
}

#[tokio::test]
async fn a_task_the_person_finished_meanwhile_gets_no_card() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    h.ok(
        "task.update",
        json!({"id": id, "expectVersion": v, "patch": {"intent": "done"}}),
    )
    .await;
    std::fs::rename(&h.ws, h.dir.path().join("moved")).unwrap();
    h.domains
        .verify
        .verify_or_tell(&id, "test")
        .await
        .unwrap_err();
    assert!(open(&h, &id).is_empty());
}
