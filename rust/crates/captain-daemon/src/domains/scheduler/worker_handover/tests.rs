use captain_core::domains::asks::AnswerParams;
use captain_core::domains::tasks::{HandedOnParams, LogParams};
use captain_core::{AskKind, AskListParams, AskState, CreateAskParams, RunRole, TaskIntent};
use captain_protocol::AskReason;
use serde_json::json;

use super::{BLOCKED, DENIED, TYPED_MARK, carried_over};
use crate::testkit::{Harness, RunCall};

async fn task(h: &Harness, title: &str, parent: Option<&str>) -> String {
    let mut p = json!({"title": title, "brief": "b", "acceptance": "a"});
    if let Some(parent) = parent {
        p["parentId"] = json!(parent);
    }
    h.ok("task.create", p).await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

fn block(h: &Harness, id: &str, actor: &str) {
    let v = h.store.query(|c| c.task_get(id)).unwrap().task.task.version;
    let p = serde_json::from_value(
        json!({"id": id, "expectVersion": v, "patch": {"intent": "blocked"}}),
    )
    .unwrap();
    h.store
        .command_as(actor, |c, ctx| c.task_update(ctx, &p))
        .unwrap();
}

fn stuck(h: &Harness, id: &str) -> Vec<captain_core::Ask> {
    let p = AskListParams {
        task_id: Some(id.to_owned()),
        state: Some(AskState::Open),
        ..AskListParams::default()
    };
    let mut items = h.store.query(|c| c.ask_list(&p)).unwrap().items;
    items.retain(|a| a.kind == AskKind::Stuck);
    items
}

/// Luke 12/21: a cleanup the sandbox stopped must reach the person as not done, with why.
#[tokio::test]
async fn a_worker_that_blocks_its_task_puts_the_reason_in_needs_you_at_once() {
    let h = Harness::new(true).await;
    let t = task(&h, "free disk space", None).await;
    let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
    let wh = &h.domains.worker_handover;
    block(&h, &t, &format!("run:{w}"));
    wh.on_turn_ended(&w, "You denied the cache clean, so nothing was freed.")
        .await
        .unwrap();
    let asks = stuck(&h, &t);
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].route_to, "user");
    assert_eq!(asks[0].run_id.as_deref(), Some(w.as_str()));
    assert!(asks[0].is_for(AskReason::WorkerBlocked));
    assert!(asks[0].body.contains("set the task blocked"));
    assert!(asks[0].body.contains("nothing was freed"));
    assert!(!asks[0].body.contains(DENIED), "no card was denied here");
    wh.on_turn_ended(&w, "Still blocked.").await.unwrap();
    assert_eq!(stuck(&h, &t).len(), 1, "one card while it is open");

    h.ok("ask.answer", json!({"id": asks[0].id, "text": "try again"}))
        .await;
    wh.on_turn_ended(&w, "Tried again, still refused.")
        .await
        .unwrap();
    let again = stuck(&h, &t);
    assert_eq!(again.len(), 1);
    assert!(again[0].body.contains("still refused"));
}

/// Told in its terminal, not on the card, which stayed and hid what the worker said next.
#[tokio::test]
async fn the_card_goes_when_its_worker_is_told_how_to_go_on() {
    for blocked in [true, false] {
        let h = Harness::new(true).await;
        let root = task(&h, "tree", None).await;
        let t = task(&h, "part", Some(&root)).await;
        let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
        if blocked {
            block(&h, &t, &format!("run:{w}"));
        }
        let wh = &h.domains.worker_handover;
        wh.on_turn_ended(&w, "No key.").await.unwrap();
        wh.on_turn_ended(&w, "No key.").await.unwrap();
        assert_eq!(stuck(&h, &t).len(), 1);
        wh.on_told(&w).unwrap();
        assert!(stuck(&h, &t).is_empty());
        wh.on_turn_ended(&w, "That key is refused.").await.unwrap();
        let again = stuck(&h, &t);
        assert_eq!(again.len(), 1, "blocked: {blocked}");
        assert!(again[0].body.contains("key is refused"));
    }
}

/// A main task: the reply on its card was taken for a conversation, and the next stop was silent.
#[tokio::test]
async fn a_worker_told_to_carry_on_from_its_card_is_heard_when_it_stops_again() {
    for (how, cards) in [("on its card", 1), ("message", 1), ("take-over", 0)] {
        let h = Harness::new(true).await;
        let t = task(&h, "alone", None).await;
        let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
        let wh = &h.domains.worker_handover;
        wh.on_turn_ended(&w, "Half done.").await.unwrap();
        wh.on_turn_ended(&w, "Half done.").await.unwrap();
        let card = stuck(&h, &t).remove(0).id;
        if how == "on its card" {
            h.ok("ask.answer", json!({"id": card, "text": "go on"}))
                .await;
        }
        let way = if how == "take-over" { how } else { "message" };
        let p = LogParams {
            id: t.clone(),
            kind: "note".into(),
            text: format!("{TYPED_MARK} worker {w} ({way}): go on"),
        };
        h.store
            .command_as("user", |c, ctx| c.task_log(ctx, &p))
            .unwrap();
        wh.on_told(&w).unwrap();
        wh.on_turn_ended(&w, "Now all done.").await.unwrap();
        assert_eq!(stuck(&h, &t).len(), cards, "{how}");
    }
}

/// Exploratory C20 (12/23): the card came a second after the cancel had stopped the worker, and
/// stayed in Needs you.
#[tokio::test]
async fn a_worker_that_was_stopped_leaves_no_card_about_its_last_turn() {
    for how in ["blocked", "cancelled", "stopped"] {
        let h = Harness::new(true).await;
        let root = task(&h, "tree", None).await;
        let part = task(&h, "part", Some(&root)).await;
        let w = h.agent(RunRole::Worker, Some(&part)).run.unwrap().id;
        let handover = &h.domains.worker_handover;
        handover.on_turn_ended(&w, "All done.").await.unwrap();
        if how == "stopped" {
            let p =
                serde_json::from_value(json!({"id": w, "to": "killed", "confidence": "certain"}))
                    .unwrap();
            h.store
                .command_as("system", |c, ctx| c.run_transition(ctx, &p))
                .unwrap();
        } else {
            let task = h.ok("task.get", json!({"id": root})).await["task"].clone();
            let patch =
                json!({"id": root, "expectVersion": task["version"], "patch": {"intent": how}});
            h.ok("task.update", patch).await;
        }
        handover.on_turn_ended(&w, "All done.").await.unwrap();
        assert!(stuck(&h, &part).is_empty(), "{how}");
    }
}

/// The reason decides, not the wording; a card from before cards had one is known by its text.
#[tokio::test]
async fn a_resumed_worker_takes_its_card_with_it() {
    let h = Harness::new(true).await;
    let t = task(&h, "free disk space", None).await;
    let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
    block(&h, &t, &format!("run:{w}"));
    let wh = &h.domains.worker_handover;
    wh.on_turn_ended(&w, "No key.").await.unwrap();
    let card = stuck(&h, &t).remove(0);
    let next = |a: &captain_core::Ask, i| carried_over(a, i, &w, "r_99999999999");
    let (reason, body) = next(&card, TaskIntent::Blocked).unwrap();
    assert_eq!(reason, AskReason::WorkerBlocked);
    assert!(
        body.contains("r_99999999") && !body.contains(&w[..10]),
        "{body}"
    );
    assert!(next(&card, TaskIntent::Todo).is_none(), "the task moved on");

    let mut reworded = card.clone();
    reworded.body = card.body.replace(BLOCKED, " gave up.");
    assert!(next(&reworded, TaskIntent::Blocked).is_some());
    let mut old = card;
    old.reason = None;
    assert!(next(&old, TaskIntent::Blocked).is_some());
    old.author = "run:r_1".into();
    assert!(
        next(&old, TaskIntent::Blocked).is_none(),
        "an agent's words"
    );
}

#[tokio::test]
async fn the_card_after_a_denied_permission_says_so() {
    let h = Harness::new(true).await;
    let t = task(&h, "free disk space", None).await;
    let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
    let p = CreateAskParams {
        goes_on_with: None,
        reason: None,
        options: Vec::new(),
        body: "Bash: rm -r cache".into(),
        task_id: Some(t.clone()),
        run_id: Some(w.clone()),
        kind: Some(AskKind::Permission),
        route_to: Some("user".into()),
        request_id: None,
    };
    let ask = h
        .store
        .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        .unwrap()
        .ask;
    let no = AnswerParams {
        id: ask.id,
        text: "deny".into(),
    };
    h.store
        .command_as("user", |c, ctx| c.ask_answer(ctx, &no))
        .unwrap();
    // A long run asks for hundreds of things; the "no" is not among the newest.
    for i in 0..210 {
        let p = CreateAskParams {
            body: format!("Bash: step {i}"),
            ..p.clone()
        };
        h.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
            .unwrap();
    }
    block(&h, &t, &format!("run:{w}"));
    h.domains
        .worker_handover
        .on_turn_ended(&w, "Nothing was freed.")
        .await
        .unwrap();
    assert!(stuck(&h, &t)[0].body.contains(DENIED));
}

/// The history comes oldest first, so what the person just typed is at its far end.
#[tokio::test]
async fn a_worker_the_person_talks_to_late_in_a_busy_task_is_left_alone() {
    let h = Harness::new(true).await;
    let t = task(&h, "long talk", None).await;
    let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
    let log = |text: String| {
        let p = LogParams {
            id: t.clone(),
            kind: "note".into(),
            text,
        };
        h.store
            .command_as("system", |c, ctx| c.task_log(ctx, &p))
            .unwrap();
    };
    (0..510).for_each(|i| log(format!("step {i}")));
    log(format!("{TYPED_MARK} worker {w} (take-over): what now?"));
    let wh = &h.domains.worker_handover;
    wh.on_turn_ended(&w, "Either works.").await.unwrap();
    let sent = |c: &RunCall| matches!(c, RunCall::Send(to, _) if *to == w);
    assert!(!h.runs.calls().iter().any(sent), "a talk, not a stop");
}

#[tokio::test]
async fn a_task_the_person_paused_raises_nothing() {
    let h = Harness::new(true).await;
    let t = task(&h, "paused", None).await;
    let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
    block(&h, &t, "user");
    h.domains
        .worker_handover
        .on_turn_ended(&w, "Stopping.")
        .await
        .unwrap();
    assert!(stuck(&h, &t).is_empty());
}

#[tokio::test]
async fn a_blocked_subtask_tells_its_leader_once() {
    let h = Harness::new(true).await;
    let root = task(&h, "root", None).await;
    let t = task(&h, "leaf", Some(&root)).await;
    let l = h.agent(RunRole::Leader, Some(&root)).run.unwrap().id;
    let w = h.agent(RunRole::Worker, Some(&t)).run.unwrap().id;
    block(&h, &t, &format!("run:{w}"));
    for _ in 0..2 {
        h.domains
            .worker_handover
            .on_turn_ended(&w, "No Docker here.")
            .await
            .unwrap();
    }
    let told = h
        .runs
        .calls()
        .into_iter()
        .filter(|c| matches!(c, RunCall::Send(to, text) if *to == l && text.contains("No Docker here.")))
        .count();
    assert_eq!(told, 1);
    assert!(stuck(&h, &t).is_empty());
}

/// Exploratory 12/26: a closing task that started from others' first commits is told to wait for
/// them, and was pressed to hand over, then put on a card, for waiting.
#[tokio::test]
async fn a_worker_that_waits_for_the_rest_of_others_work_is_left_alone() {
    let h = Harness::new(true).await;
    let root = task(&h, "tree", None).await;
    let engine = task(&h, "Engine", Some(&root)).await;
    let close = task(&h, "Close", Some(&root)).await;
    h.ok(
        "task.addDep",
        json!({"blockerId": engine, "blockedId": close}),
    )
    .await;
    let p = HandedOnParams {
        id: engine.clone(),
        to: vec![close.clone()],
    };
    h.store
        .command_as("system", |c, ctx| c.task_handed_on(ctx, &p))
        .unwrap();
    let w = h.agent(RunRole::Worker, Some(&close)).run.unwrap().id;
    let wh = &h.domains.worker_handover;
    let reminders = || {
        let calls = h.runs.calls().into_iter();
        let sent = calls.filter_map(|c| match c {
            RunCall::Send(to, t) if to == w && t.contains("Your turn ended") => Some(t),
            _ => None,
        });
        sent.collect::<Vec<_>>()
    };
    for _ in 0..3 {
        wh.on_turn_ended(&w, "Waiting for Engine.").await.unwrap();
    }
    assert!(reminders().is_empty(), "it cannot hand over yet");
    assert!(stuck(&h, &close).is_empty());
    // With one that waits for it, it may: it is asked once.
    let last = task(&h, "Last", Some(&root)).await;
    let dep = json!({"blockerId": close, "blockedId": last});
    h.ok("task.addDep", dep).await;
    for _ in 0..2 {
        wh.on_turn_ended(&w, "Waiting for Engine.").await.unwrap();
    }
    assert_eq!(reminders().len(), 1);
    assert!(reminders()[0].contains("needs the rest of \"Engine\", end your turn"));
    assert!(stuck(&h, &close).is_empty());

    let v = h
        .store
        .query(|c| c.task_get(&engine))
        .unwrap()
        .task
        .task
        .version;
    let done = json!({"id": engine, "expectVersion": v, "patch": {"intent": "done"}});
    h.ok("task.update", done).await;
    wh.on_turn_ended(&w, "Hm.").await.unwrap();
    assert_eq!(stuck(&h, &close).len(), 1, "nothing is left to wait for");
}
