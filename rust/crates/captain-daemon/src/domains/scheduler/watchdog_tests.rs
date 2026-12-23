use serde_json::json;

use super::*;
use crate::testkit::{Harness, live_run};

async fn ended(h: &Harness, title: &str) -> String {
    let v = h
        .ok(
            "task.create",
            json!({"title": title, "brief": "b", "acceptance": "a", "phase": "approved"}),
        )
        .await;
    let task = v["task"]["id"].as_str().unwrap().to_owned();
    end_a_run(h, &task);
    task
}

fn end_a_run(h: &Harness, task: &str) {
    let run = live_run(&h.store, Some(task), captain_core::RunRole::Worker).id;
    for to in ["working", "exited"] {
        h.rt.clock.advance(1000);
        let p =
            serde_json::from_value(json!({"id": run, "to": to, "confidence": "certain"})).unwrap();
        h.store
            .command_as("system", |c, ctx| c.run_transition(ctx, &p))
            .unwrap();
    }
}

fn passes(h: &Harness, n: u32) {
    for _ in 0..n {
        h.rt.clock.advance(1000);
        h.domains.watchdog.pass().unwrap();
    }
}

fn open(h: &Harness) -> Vec<Ask> {
    let mut cards = h.domains.watchdog.cards(AskState::Open).unwrap();
    cards.retain(is_ours);
    cards
}

#[tokio::test]
async fn one_card_after_several_passes_and_never_a_second() {
    let h = Harness::new(true).await;
    let task = ended(&h, "Fix it").await;
    passes(&h, PASSES - 1);
    assert_eq!(open(&h).len(), 0, "it may just be between two steps");
    passes(&h, 1);
    let cards = open(&h);
    assert_eq!(cards.len(), 1);
    let id = short_id(&task);
    assert_eq!(
        cards[0].body,
        format!(
            "Nothing is moving \"Fix it\" ({id}): its agent ended without handing it over. Start it again (`capi run start {id}`), or verify it if the work is there (`capi task verify {id}`)."
        )
    );
    passes(&h, 3 * PASSES);
    assert_eq!(open(&h).len(), 1);
}

#[tokio::test]
async fn it_closes_when_the_task_moves_and_comes_back_for_a_new_stall() {
    let h = Harness::new(true).await;
    let task = ended(&h, "Fix it").await;
    passes(&h, PASSES);
    let run = live_run(&h.store, Some(&task), captain_core::RunRole::Worker).id;
    passes(&h, 1);
    assert_eq!(open(&h).len(), 0);
    let p = serde_json::from_value(json!({"id": run, "to": "exited", "confidence": "certain"}))
        .unwrap();
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap();
    passes(&h, PASSES);
    assert_eq!(open(&h).len(), 1);
}

#[tokio::test]
async fn a_card_the_person_dismissed_stays_away_until_something_moves() {
    let h = Harness::new(true).await;
    let task = ended(&h, "Fix it").await;
    passes(&h, PASSES);
    h.ok("ask.dismiss", json!({"id": open(&h)[0].id})).await;
    passes(&h, 3 * PASSES);
    assert_eq!(open(&h).len(), 0);
    end_a_run(&h, &task);
    passes(&h, PASSES);
    assert_eq!(open(&h).len(), 1);
}

#[tokio::test]
async fn one_card_for_a_tree_and_one_for_each_main_task() {
    let h = Harness::new(true).await;
    let root = ended(&h, "Tree").await;
    for title in ["One", "Two"] {
        let v = h
            .ok(
                "task.create",
                json!({"title": title, "brief": "b", "acceptance": "a", "phase": "approved", "parentId": root}),
            )
            .await;
        end_a_run(&h, v["task"]["id"].as_str().unwrap());
    }
    ended(&h, "Other").await;
    passes(&h, PASSES);
    let bodies: Vec<String> = open(&h).into_iter().map(|a| a.body).collect();
    assert_eq!(bodies.len(), 2, "{bodies:?}");
    assert!(
        bodies
            .iter()
            .any(|b| b.contains("moving \"One\"") && b.ends_with("in this tree: \"Two\".")),
        "{bodies:?}"
    );
}

#[tokio::test]
async fn an_agents_own_card_the_person_dismissed_is_not_told_again() {
    let h = Harness::new(true).await;
    let v = h
        .ok(
            "task.create",
            json!({"title": "T", "brief": "b", "acceptance": "a", "phase": "approved"}),
        )
        .await;
    let task = v["task"]["id"].as_str().unwrap();
    let run = live_run(&h.store, Some(task), captain_core::RunRole::Worker).id;
    for to in ["working", "errored"] {
        let p =
            serde_json::from_value(json!({"id": run, "to": to, "confidence": "certain"})).unwrap();
        h.store
            .command_as("system", |c, ctx| c.run_transition(ctx, &p))
            .unwrap();
    }
    let p = CreateAskParams {
        body: "Claude stopped with an error".into(),
        task_id: Some(task.to_owned()),
        run_id: Some(run),
        kind: Some(AskKind::Stuck),
        route_to: Some("user".into()),
        ..CreateAskParams::default()
    };
    h.store
        .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        .unwrap();
    h.rt.clock.advance(1000);
    let card = h.domains.watchdog.cards(AskState::Open).unwrap()[0]
        .id
        .clone();
    h.ok("ask.dismiss", json!({"id": card})).await;
    passes(&h, 3 * PASSES);
    assert_eq!(open(&h).len(), 0);
}

#[tokio::test]
async fn forgotten_drafts_get_a_card_that_keeps_up_with_them() {
    let h = Harness::new(true).await;
    let new = async |title: &str, phase: &str, parent: Option<&str>| {
        let mut p = json!({"title": title, "brief": "b", "acceptance": "a", "phase": phase});
        if let Some(parent) = parent {
            p["parentId"] = json!(parent);
        }
        let v = h.ok("task.create", p).await;
        v["task"]["id"].as_str().unwrap().to_owned()
    };
    let root = new("Shop", "approved", None).await;
    let docs = new("Docs", "draft", Some(&root)).await;
    let demo = new("Demo", "draft", Some(&root)).await;
    passes(&h, SLOW_PASSES - 1);
    assert_eq!(open(&h).len(), 0);
    passes(&h, 1);
    let card = open(&h).remove(0);
    assert_eq!(
        card.body,
        format!(
            "Nothing is moving \"Shop\" ({}): all that is left under it are drafts nobody approved. Approve them on the plan page (or `capi plan approve <draft>`), or delete those no longer needed. Drafts: \"Docs\", \"Demo\".",
            short_id(&root)
        )
    );
    h.ok("task.delete", json!({"id": docs})).await;
    passes(&h, 1);
    let cards = open(&h);
    assert_eq!(cards.len(), 1, "a new card, without the draft that is gone");
    assert!(cards[0].body.ends_with("Drafts: \"Demo\"."));
    let v = h.ok("task.get", json!({"id": demo})).await["task"]["version"].clone();
    h.ok("plan.approve", json!({"id": demo, "expectVersion": v}))
        .await;
    passes(&h, 1);
    assert_eq!(open(&h).len(), 0);
}
