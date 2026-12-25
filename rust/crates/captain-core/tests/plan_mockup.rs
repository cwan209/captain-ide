#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The mockup of a plan (protocol 1.73): part of what is approved, and told to those who build it.

use captain_core::domains::plans::{SetMockupParams, SetPartsParams};
use captain_core::domains::tasks::{ApproveParams, TaskCreateParams};
use captain_core::{Core, Ctx, TaskPhase};
use serde_json::{Value, json};

fn ctx(actor: &str) -> Ctx {
    Ctx::new(actor, "2026-12-25T07:00:00.000Z")
}

fn task(core: &mut Core, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: "t".into(),
        brief: Some("b".into()),
        acceptance: Some("a".into()),
        parent_id: parent.map(Into::into),
        phase: Some(TaskPhase::Draft),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx("user"), &p).unwrap().result.task.id
}

fn mockup(id: &str, version: i64, mockup: &Value) -> SetMockupParams {
    serde_json::from_value(json!({"id": id, "expectVersion": version, "mockup": mockup})).unwrap()
}

fn site(c: char) -> Value {
    json!({"hash": c.to_string().repeat(64), "pages": [{"title": "Home", "at": "#home"}]})
}

#[test]
fn a_mockup_and_the_words_of_a_plan_are_written_apart() {
    let mut core = Core::open_in_memory().unwrap();
    let id = task(&mut core, None);
    core.plan_set_mockup(&ctx("user"), &mockup(&id, 0, &site('a')))
        .unwrap();
    let parts: SetPartsParams = serde_json::from_value(json!({
        "id": id, "expectVersion": 1, "parts": {"goal": "A site", "decisions": [
            {"choice": "Pots first", "why": "w", "page": "#home",
             "alternatives": [{"choice": "Times first", "page": "#home-b"}]}]}
    }))
    .unwrap();
    let plan = core
        .plan_set_parts(&ctx("user"), &parts)
        .unwrap()
        .result
        .plan;
    assert_eq!(plan.version, 2);
    assert_eq!(plan.mockup.unwrap().pages[0].at, "#home");
    let plan = core
        .plan_set_mockup(
            &ctx("user"),
            &mockup(&id, 2, &json!({"without": "one label"})),
        )
        .unwrap()
        .result
        .plan;
    assert_eq!(plan.version, 3, "an approval of version 2 no longer fits");
    let parts = plan.parts.unwrap();
    assert_eq!(parts.goal, "A site");
    assert_eq!(
        parts.decisions[0].alternatives[0].page.as_deref(),
        Some("#home-b")
    );
    assert_eq!(core.check_state().unwrap().replay, Vec::<String>::new());

    for wrong in [
        json!({}),
        json!({"hash": "a".repeat(64)}),
        json!({"pages": [{"title": "Home", "at": "#home"}], "without": "x"}),
    ] {
        assert!(
            core.plan_set_mockup(&ctx("user"), &mockup(&id, 3, &wrong))
                .is_err()
        );
    }
}

#[test]
fn every_task_below_hears_of_the_mockup_that_was_approved() {
    let mut core = Core::open_in_memory().unwrap();
    let root = task(&mut core, None);
    let part = task(&mut core, Some(&root));
    let leaf = task(&mut core, Some(&part));
    core.plan_set_mockup(&ctx("user"), &mockup(&root, 0, &site('a')))
        .unwrap();
    assert!(
        !core
            .task_brief(&leaf)
            .unwrap()
            .brief
            .contains("How it will look")
    );
    let version = core.task_get(&root).unwrap().task.task.version;
    let p = ApproveParams {
        id: root.clone(),
        expect_version: version,
        seen: None,
    };
    core.plan_approve(&ctx("user"), &p).unwrap();
    let brief = core.task_brief(&leaf).unwrap().brief;
    assert!(brief.contains(&format!("mockup-file {root} --hash {}", "a".repeat(64))));
    assert!(brief.contains("Home (`#home`)") && !brief.contains("newer one"));

    core.plan_set_mockup(&ctx("run:r_1"), &mockup(&root, 1, &site('b')))
        .unwrap();
    let brief = core.task_brief(&leaf).unwrap().brief;
    assert!(brief.contains(&"a".repeat(64)) && !brief.contains(&"b".repeat(64)));
    assert!(brief.contains("newer one"));
}
