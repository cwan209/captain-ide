#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A cancelled task is no part of the plan's text: it neither shows nor takes a number (12/24).

use captain_core::domains::tasks::{AddDepParams, TaskCreateParams, TaskPatch, UpdateParams};
use captain_core::{Core, Ctx, TaskIntent, TaskPhase};

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-24T07:40:00.000Z")
}

fn create(core: &mut Core, title: &str, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: title.into(),
        parent_id: parent.map(str::to_owned),
        phase: Some(TaskPhase::Draft),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task.id
}

#[test]
fn a_dropped_part_neither_shows_nor_takes_a_number() {
    let mut core = Core::open_in_memory().unwrap();
    let root = create(&mut core, "Plan", None);
    let empty = create(&mut core, "Empty part", Some(&root));
    create(&mut core, "Inside it", Some(&empty));
    let kept = create(&mut core, "Kept part", Some(&root));
    let dep = AddDepParams {
        blocker_id: empty.clone(),
        blocked_id: kept,
    };
    core.task_add_dep(&ctx(), &dep).unwrap();
    let text = |core: &Core| core.plan_get(&root).unwrap().markdown;
    assert!(text(&core).contains("### 2 Kept part"));
    assert!(text(&core).contains("after: Empty part"));

    let p = UpdateParams {
        id: empty.clone(),
        expect_version: core.task_get(&empty).unwrap().task.task.version,
        patch: TaskPatch {
            intent: Some(TaskIntent::Cancelled),
            ..TaskPatch::default()
        },
    };
    core.task_update(&ctx(), &p).unwrap();
    let after = text(&core);
    assert!(after.contains("### 1 Kept part"), "{after}");
    assert!(!after.contains("Empty part") && !after.contains("Inside it"));
}
