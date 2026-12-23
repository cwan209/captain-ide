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
