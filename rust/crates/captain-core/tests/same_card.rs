#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! After a restart the daemon raises again what it had already told: one card, not one more each time.

use captain_core::domains::tasks::TaskCreateParams;
use captain_core::{AskKind, AskListParams, AskState, Core, CreateAskParams, Ctx};
use serde_json::json;

fn at(actor: &str, minute: u8) -> Ctx {
    Ctx::new(actor, format!("2026-12-22T19:{minute:02}:00.000Z"))
}

fn raise(core: &mut Core, ctx: &Ctx, task: Option<&str>, kind: AskKind, body: &str) -> String {
    let p = CreateAskParams {
        body: body.into(),
        task_id: task.map(str::to_owned),
        kind: Some(kind),
        ..CreateAskParams::default()
    };
    core.ask_create(ctx, &p).unwrap().result.ask.id
}

fn open(core: &Core) -> Vec<String> {
    let p = AskListParams {
        state: Some(AskState::Open),
        ..AskListParams::default()
    };
    let asks = core.ask_list(&p).unwrap().items;
    asks.into_iter().map(|a| a.id).collect()
}

fn setup() -> (Core, String) {
    let mut core = Core::open_in_memory().unwrap();
    let p = TaskCreateParams {
        title: "t".into(),
        ..TaskCreateParams::default()
    };
    let id = core.task_create(&at("user", 0), &p).unwrap();
    (core, id.result.task.id)
}

#[test]
fn the_same_card_is_raised_once() {
    let (mut core, t) = setup();
    for task in [Some(t.as_str()), None] {
        let first = raise(
            &mut core,
            &at("system", 1),
            task,
            AskKind::Stuck,
            "conflict",
        );
        let again = raise(
            &mut core,
            &at("system", 2),
            task,
            AskKind::Stuck,
            "conflict",
        );
        assert_eq!(first, again);
        raise(&mut core, &at("system", 3), task, AskKind::Stuck, "another");
    }
    assert_eq!(open(&core).len(), 4);
}

#[test]
fn after_the_task_changed_it_is_news_and_replaces_the_old_card() {
    let (mut core, t) = setup();
    let first = raise(
        &mut core,
        &at("system", 1),
        Some(&t),
        AskKind::Stuck,
        "conflict",
    );
    let v = core.task_get(&t).unwrap().task.task.version;
    let p = serde_json::from_value(
        json!({"id": t, "expectVersion": v, "patch": {"brief": "keep both"}}),
    )
    .unwrap();
    core.task_update(&at("user", 2), &p).unwrap();
    let again = raise(
        &mut core,
        &at("system", 3),
        Some(&t),
        AskKind::Stuck,
        "conflict",
    );
    assert_ne!(first, again);
    assert_eq!(open(&core), [again]);
}

#[test]
fn a_closed_card_an_agents_question_and_a_permission_do_not_count() {
    let (mut core, t) = setup();
    let first = raise(
        &mut core,
        &at("system", 1),
        Some(&t),
        AskKind::Stuck,
        "conflict",
    );
    let p = serde_json::from_value(json!({"id": first})).unwrap();
    core.ask_dismiss(&at("user", 2), &p).unwrap();
    raise(
        &mut core,
        &at("system", 3),
        Some(&t),
        AskKind::Stuck,
        "conflict",
    );
    for (actor, kind) in [
        ("run:r_1", AskKind::Question),
        ("system", AskKind::Permission),
    ] {
        for _ in 0..2 {
            raise(&mut core, &at(actor, 4), Some(&t), kind, "Bash: ls");
        }
    }
    assert_eq!(open(&core).len(), 5);
}
