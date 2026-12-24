#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A cancelled blocker no longer holds its dependents back (#670): cancelling a task that "Final
//! check" waited on left that check waiting forever. Batches already drop cancelled tasks.

use captain_core::domains::tasks::{AddDepParams, TaskCreateParams, TaskPatch, UpdateParams};
use captain_core::{Core, Ctx, TaskIntent, TaskPhase};

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-21T03:30:00.000Z")
}

fn create(core: &mut Core, title: &str) -> String {
    create_under(core, title, None)
}

fn create_under(core: &mut Core, title: &str, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: title.into(),
        parent_id: parent.map(str::to_owned),
        phase: Some(TaskPhase::Approved),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task.id
}

fn set_intent(core: &mut Core, id: &str, intent: TaskIntent) {
    let v = core.task_get(id).unwrap().task.task.version;
    let p = UpdateParams {
        id: id.into(),
        expect_version: v,
        patch: TaskPatch {
            intent: Some(intent),
            ..TaskPatch::default()
        },
    };
    core.task_update(&ctx(), &p).unwrap();
}

fn ready(core: &Core, id: &str) -> bool {
    core.task_get(id).unwrap().task.ready
}

#[test]
fn a_cancelled_blocker_lets_its_dependent_start() {
    let mut core = Core::open_in_memory().unwrap();
    let a = create(&mut core, "a");
    let b = create(&mut core, "b");
    let check = create(&mut core, "final check");
    for blocker in [&a, &b] {
        let p = AddDepParams {
            blocker_id: blocker.clone(),
            blocked_id: check.clone(),
        };
        core.task_add_dep(&ctx(), &p).unwrap();
    }
    assert!(!ready(&core, &check));
    set_intent(&mut core, &a, TaskIntent::Done);
    assert!(!ready(&core, &check), "b still to do");
    set_intent(&mut core, &b, TaskIntent::Cancelled);
    assert!(ready(&core, &check), "nothing left to wait for");
    // Reopening the cancelled one makes the check wait again.
    set_intent(&mut core, &b, TaskIntent::Todo);
    assert!(!ready(&core, &check));
}

/// Exploratory TQ81 (12/24): only the part was cancelled, what is left in it stays "todo".
#[test]
fn a_blocker_in_a_cancelled_part_lets_its_dependent_start() {
    let mut core = Core::open_in_memory().unwrap();
    let root = create(&mut core, "plan");
    let part = create_under(&mut core, "part", Some(&root));
    let first = create_under(&mut core, "in the part", Some(&part));
    let check = create_under(&mut core, "elsewhere", Some(&root));
    let p = AddDepParams {
        blocker_id: first.clone(),
        blocked_id: check.clone(),
    };
    core.task_add_dep(&ctx(), &p).unwrap();
    assert!(!ready(&core, &check));
    set_intent(&mut core, &part, TaskIntent::Cancelled);
    assert!(ready(&core, &check), "nothing in the part is done any more");
    set_intent(&mut core, &part, TaskIntent::Todo);
    assert!(!ready(&core, &check), "taken up again");
}
