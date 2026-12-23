use captain_core::domains::asks::{AnswerParams, CreateAskParams};
use serde_json::json;

use super::*;
use crate::caller::CallerRun;
use crate::testkit;

fn agent(actor: &str, kind: Role) -> Caller {
    Caller {
        actor: actor.into(),
        kind,
        run: Some(CallerRun {
            id: "r_1".into(),
            role: kind,
            task_id: None,
            trial_id: None,
        }),
        token: None,
    }
}

fn makes(store: &Store, actor: &str, n: u32) {
    for i in 0..n {
        let p = serde_json::from_value(json!({"title": format!("t{i}"), "phase": "approved"}));
        store
            .command_as(actor, |c, ctx| c.task_create(ctx, &p.unwrap()))
            .unwrap();
    }
}

fn asks_and_hears(store: &Store, actor: &str) {
    let p = CreateAskParams {
        body: "May I make one more?".into(),
        route_to: Some("user".into()),
        ..CreateAskParams::default()
    };
    let ask = store
        .command_as(actor, |c, ctx| c.ask_create(ctx, &p))
        .unwrap()
        .ask;
    let p = AnswerParams {
        id: ask.id,
        text: "yes".into(),
    };
    store
        .command_as("user", |c, ctx| c.ask_answer(ctx, &p))
        .unwrap();
}

/// Real use, 12/23: the person allowed one more on a card, and it was refused again.
#[tokio::test]
async fn the_persons_answer_lets_an_agent_go_on() {
    let rt = testkit::runtime();
    let store = testkit::store(&rt);
    let limits = Limiter::new(AgentLimits::default(), rt.clock.clone());
    for (actor, kind) in [("captain", Role::Captain), ("run:r_1", Role::Leader)] {
        let me = agent(actor, kind);
        let may = |draft| limits.create_task(&me, None, &store, draft);
        makes(&store, actor, 7);
        may(false).unwrap();
        makes(&store, actor, 1);
        let refused = may(false).unwrap_err();
        assert!(refused.body.message.contains("8 tasks"), "{refused}");
        assert_eq!(may(true).is_ok(), kind == Role::Captain);
        rt.clock.advance(1000);
        asks_and_hears(&store, actor);
        rt.clock.advance(1000);
        may(false).unwrap();
        // Eight more, not without end.
        makes(&store, actor, 8);
        may(false).unwrap_err();
    }
}

/// A leader's plan of nine subtasks was refused at the ninth (12/23): a plan only the person can
/// approve has no limit, and what they approved does not count against its leader afterwards.
#[tokio::test]
async fn a_plan_has_no_limit_and_its_approval_starts_the_count() {
    let rt = testkit::runtime();
    let store = testkit::store(&rt);
    let limits = Limiter::new(AgentLimits::default(), rt.clock.clone());
    let me = agent("run:r_1", Role::Leader);
    let new = |actor: &str, parent: Option<&str>| {
        let p = serde_json::from_value(
            json!({"title": "t", "phase": "draft", "parentId": parent, "brief": "b", "acceptance": "a"}),
        );
        store
            .command_as(actor, |c, ctx| c.task_create(ctx, &p.unwrap()))
            .unwrap()
            .task
    };
    let root = new("user", None);
    let part = new("run:r_1", Some(&root.id));
    for _ in 0..11 {
        limits
            .create_task(&me, Some(&part.id), &store, true)
            .unwrap();
        new("run:r_1", Some(&part.id));
    }

    rt.clock.advance(1000);
    let p = serde_json::from_value(json!({"id": root.id, "expectVersion": root.version}));
    store
        .command_as("user", |c, ctx| c.plan_approve(ctx, &p.unwrap()))
        .unwrap();
    rt.clock.advance(1000);

    // A draft in an approved tree is one its leader may approve itself, so it counts.
    for _ in 0..8 {
        limits
            .create_task(&me, Some(&part.id), &store, true)
            .unwrap();
        new("run:r_1", Some(&part.id));
    }
    let refused = limits.create_task(&me, Some(&part.id), &store, true);
    assert!(refused.unwrap_err().body.message.contains("8 tasks"));
}
