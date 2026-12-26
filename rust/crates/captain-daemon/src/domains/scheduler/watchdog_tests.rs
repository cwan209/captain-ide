use captain_core::domains::runs::RunListParams;
use serde_json::json;

use super::super::next_step::last_worker;
use super::*;
use crate::testkit::{Harness, RunCall, live_run, set_intent_as};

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
    let runs = h.store.query(|c| c.run_list(&RunListParams::default()));
    let run = short_id(&runs.unwrap().items[0].id);
    assert_eq!(
        cards[0].body,
        format!(
            "Nothing is moving \"Fix it\" ({id}): its agent ended without handing it over. Let it go on where it stopped (`capi run send {run} --text \"…\"`), or verify it if the work is there (`capi task verify {id}`)."
        )
    );
    passes(&h, 3 * PASSES);
    assert_eq!(open(&h).len(), 1);
}

/// The live one, once there is one.
async fn verifier(h: &Harness) -> captain_core::Run {
    for _ in 0..500 {
        let active = h.store.query(Core::runs_active).unwrap();
        let mut runs = active.into_iter().map(|r| r.run);
        if let Some(run) = runs.find(|r| r.role == captain_core::RunRole::Verifier) {
            return run;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("no verifier started");
}

#[tokio::test]
async fn a_lost_check_is_started_once_more_and_then_the_person_hears_of_it() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let task = ended(&h, "Fix it").await;
    set_intent_as(&h.store, "system", &task, captain_core::TaskIntent::Verify);
    passes(&h, 1);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!h.domains.verify.is_checking(&task), "one look is no proof");
    passes(&h, 1);
    let run = verifier(&h).await;
    h.domains.verify.lose(&task);
    let p = json!({"id": run.id, "to": "exited", "confidence": "certain"});
    let p = serde_json::from_value(p).unwrap();
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap();
    passes(&h, 2 * PASSES);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!h.domains.verify.is_checking(&task), "not a third time");
    assert_eq!(open(&h).len(), 1);
}

/// "Dismiss" on "stopped without a verdict": the check ran again by itself, ended the same way, and
/// the card was back after three minutes (real Claude, 12/26).
#[tokio::test]
async fn a_check_whose_card_the_person_dismissed_does_not_start_again() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let task = ended(&h, "Fix it").await;
    set_intent_as(&h.store, "system", &task, captain_core::TaskIntent::Verify);
    h.rt.clock.advance(1000);
    let p = CreateAskParams {
        body: "The verifier abc123 stopped without a verdict. Look at its output".into(),
        task_id: Some(task.clone()),
        kind: Some(AskKind::Stuck),
        route_to: Some("user".into()),
        ..CreateAskParams::default()
    };
    let card = h
        .store
        .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        .unwrap();
    h.rt.clock.advance(1000);
    h.ok("ask.dismiss", json!({"id": card.ask.id})).await;
    passes(&h, 3 * PASSES);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert!(!h.domains.verify.is_checking(&task));
    assert_eq!(open(&h).len(), 0, "nor under another name");
    // Work on it since: its check counts again.
    end_a_run(&h, &task);
    passes(&h, 2);
    verifier(&h).await;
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
async fn a_card_the_person_answered_leaves_time_to_act_on_it() {
    let h = Harness::new(true).await;
    ended(&h, "Fix it").await;
    passes(&h, PASSES);
    for _ in 0..2 {
        let answer = json!({"id": open(&h)[0].id, "text": "Quoll, please finish it"});
        h.ok("ask.answer", answer).await;
        passes(&h, PASSES - 1);
        assert_eq!(open(&h).len(), 0, "Quoll may be at it");
        passes(&h, 1);
        assert_eq!(open(&h).len(), 1, "nothing came of it");
    }
}

/// The card came in the second between the answer and the agent's next turn.
#[tokio::test]
async fn an_answer_to_the_agent_leaves_it_time_to_go_on() {
    let h = Harness::new(true).await;
    let task = ended(&h, "Fix it").await;
    passes(&h, PASSES - 1);
    let p = json!({"body": "Which port?", "taskId": task, "kind": "question", "routeTo": "user"});
    let p = serde_json::from_value(p).unwrap();
    let ask = h
        .store
        .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        .unwrap()
        .ask;
    h.ok("ask.answer", json!({"id": ask.id, "text": "8080"}))
        .await;
    passes(&h, PASSES - 1);
    assert_eq!(open(&h).len(), 0, "it may just have heard the answer");
    passes(&h, 1);
    assert_eq!(open(&h).len(), 1, "nothing came of it");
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
async fn a_question_its_leader_leaves_goes_to_the_person_instead_of_a_card() {
    let h = Harness::new(true).await;
    let root = json!({"title": "Whole", "brief": "b", "acceptance": "a", "phase": "approved"});
    let root = h.ok("task.create", root).await;
    let part = json!({"title": "Part", "brief": "b", "acceptance": "a", "phase": "approved", "parentId": root["task"]["id"]});
    let part = h.ok("task.create", part).await;
    let task = part["task"]["id"].as_str().unwrap();
    let run = live_run(&h.store, Some(task), captain_core::RunRole::Worker).id;
    let p = CreateAskParams {
        body: "Which file is it?".into(),
        task_id: Some(task.to_owned()),
        run_id: Some(run.clone()),
        kind: Some(AskKind::Question),
        route_to: Some("leader".into()),
        ..CreateAskParams::default()
    };
    h.store
        .command_as(&format!("run:{run}"), |c, ctx| c.ask_create(ctx, &p))
        .unwrap();
    for to in ["working", "idle"] {
        let p =
            serde_json::from_value(json!({"id": run, "to": to, "confidence": "certain"})).unwrap();
        h.store
            .command_as("system", |c, ctx| c.run_transition(ctx, &p))
            .unwrap();
    }
    let with_person = || -> Vec<String> {
        let cards = h.domains.watchdog.cards(AskState::Open).unwrap();
        cards.into_iter().map(|a| a.body).collect()
    };
    passes(&h, SLOW_PASSES - 1);
    assert_eq!(
        with_person(),
        Vec::<String>::new(),
        "its leader may still answer"
    );
    passes(&h, 1);
    assert_eq!(with_person(), vec!["Which file is it?"]);
    passes(&h, 2 * SLOW_PASSES);
    assert_eq!(with_person(), vec!["Which file is it?"]);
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

#[tokio::test]
async fn an_agent_that_ended_goes_on_when_its_card_is_answered_so() {
    let h = Harness::new(true).await;
    let task = ended(&h, "Fix it").await;
    let sent = |h: &Harness| {
        let mut calls = h.runs.calls();
        calls.retain(|c| matches!(c, RunCall::Send(..)));
        calls
    };
    for (answer, goes_on) in [("I will do it myself", 0), (GO_ON, 1)] {
        passes(&h, PASSES);
        let card = open(&h).pop().unwrap();
        assert_eq!(card.options, [GO_ON]);
        h.ok("ask.answer", json!({"id": card.id, "text": answer}))
            .await;
        h.domains.watchdog.go_on(&card.id).await.unwrap();
        assert_eq!(sent(&h).len(), goes_on, "{answer}");
    }
    let RunCall::Send(run, _) = &sent(&h)[0] else {
        unreachable!()
    };
    let last = h.store.query(|c| last_worker(c, &task)).unwrap().unwrap();
    assert_eq!(run, &last.id);
}

#[tokio::test]
async fn what_an_agent_set_blocked_goes_on_when_its_card_is_answered_so() {
    let h = Harness::new(true).await;
    let mut new = json!({"title": "T", "brief": "b", "acceptance": "a", "phase": "approved"});
    let id = |v: serde_json::Value| v["task"]["id"].as_str().unwrap().to_owned();
    let root = id(h.ok("task.create", new.clone()).await);
    new["parentId"] = json!(root);
    let leaf = id(h.ok("task.create", new).await);
    let intent = |t: &str| h.store.query(|c| c.task_get(t)).unwrap().task.task.intent;
    for task in [&leaf, &root] {
        set_intent_as(&h.store, "run:r_leader", task, TaskIntent::Blocked);
        passes(&h, SLOW_PASSES);
        let card = open(&h).pop().unwrap();
        assert_eq!(card.task_id.as_ref(), Some(task));
        h.ok("ask.answer", json!({"id": card.id, "text": GO_ON}))
            .await;
        h.domains.watchdog.go_on(&card.id).await.unwrap();
        assert_eq!(intent(task), TaskIntent::Todo);
    }
    assert!(
        h.runs
            .calls()
            .iter()
            .all(|c| !matches!(c, RunCall::Send(..)))
    );
}
