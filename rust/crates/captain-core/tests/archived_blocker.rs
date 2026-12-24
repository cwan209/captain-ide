#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! An archived blocker no longer holds its dependents back (exploratory W2, 12/22): the tasks after
//! an archived subtask waited for good, with nothing to say what they waited on. As with a cancelled
//! one (#670).

use captain_core::domains::tasks::{AddDepParams, IdParams, TaskCreateParams};
use captain_core::{Core, Ctx, TaskPhase};

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-22T12:45:00.000Z")
}

fn create(core: &mut Core, title: &str) -> String {
    let p = TaskCreateParams {
        title: title.into(),
        phase: Some(TaskPhase::Approved),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task.id
}

fn ready(core: &Core, id: &str) -> bool {
    core.task_get(id).unwrap().task.ready
}

#[test]
fn an_archived_blocker_lets_its_dependent_start_until_it_is_restored() {
    let mut core = Core::open_in_memory().unwrap();
    let a = create(&mut core, "a");
    let b = create(&mut core, "b");
    let c = create(&mut core, "c");
    for (blocker, blocked) in [(&a, &b), (&b, &c)] {
        let p = AddDepParams {
            blocker_id: blocker.clone(),
            blocked_id: blocked.clone(),
        };
        core.task_add_dep(&ctx(), &p).unwrap();
    }
    assert!(!ready(&core, &b));
    let a: IdParams = serde_json::from_value(serde_json::json!({"id": a})).unwrap();
    core.task_archive(&ctx(), &a).unwrap();
    assert!(ready(&core, &b), "nothing left to wait for");
    assert!(!ready(&core, &c), "b is still to do");
    core.task_unarchive(&ctx(), &a).unwrap();
    assert!(!ready(&core, &b), "it is wanted again");
}

/// A dependency made while both were archived was not checked, and the restored child waited for its
/// own parent for good (eight clients at once, 12/23).
#[test]
fn restoring_does_not_bring_back_a_deadlock() {
    let mut core = Core::open_in_memory().unwrap();
    let parent = create(&mut core, "parent");
    let p = TaskCreateParams {
        title: "child".into(),
        parent_id: Some(parent.clone()),
        phase: Some(TaskPhase::Approved),
        ..TaskCreateParams::default()
    };
    let child = core.task_create(&ctx(), &p).unwrap().result.task.id;
    let id: IdParams = serde_json::from_value(serde_json::json!({"id": parent})).unwrap();
    core.task_archive(&ctx(), &id).unwrap();
    let dep = AddDepParams {
        blocker_id: parent,
        blocked_id: child,
    };
    core.task_add_dep(&ctx(), &dep).unwrap();
    let refused = core.task_unarchive(&ctx(), &id).unwrap_err();
    assert!(refused.to_string().contains("deadlock"), "{refused}");
    core.task_remove_dep(&ctx(), &dep).unwrap();
    assert_eq!(
        core.task_unarchive(&ctx(), &id)
            .unwrap()
            .result
            .restored
            .len(),
        2
    );
}

/// So did one made while the blocker was cancelled: reopened under the task that waits for it, both
/// stood still for good with nothing said (exploratory LD68, 12/23).
#[test]
fn reopening_a_cancelled_task_does_not_make_a_deadlock() {
    let mut core = Core::open_in_memory().unwrap();
    let parent = create(&mut core, "parent");
    let child = create(&mut core, "child");
    let dep = AddDepParams {
        blocker_id: child.clone(),
        blocked_id: parent.clone(),
    };
    core.task_add_dep(&ctx(), &dep).unwrap();
    let set = |core: &mut Core, intent: &str| {
        let version = core.task_get(&child).unwrap().task.task.version;
        let p = serde_json::from_value(
            serde_json::json!({"id": child, "expectVersion": version, "patch": {"intent": intent}}),
        )
        .unwrap();
        core.task_update(&ctx(), &p).map(|_| version + 1)
    };
    let version = set(&mut core, "cancelled").unwrap();
    let p = serde_json::from_value(
        serde_json::json!({"id": child, "expectVersion": version, "newParentId": parent}),
    )
    .unwrap();
    core.task_move(&ctx(), &p).unwrap();
    let refused = set(&mut core, "todo").unwrap_err();
    assert!(refused.to_string().contains("deadlock"), "{refused}");
    core.task_remove_dep(&ctx(), &dep).unwrap();
    set(&mut core, "todo").unwrap();
}
