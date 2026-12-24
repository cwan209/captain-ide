#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! "Do it once I have merged this" (real Claude, 12/24): done is not enough, the PR has to be merged.

use captain_core::domains::tasks::{
    AddDepParams, BlockParams, TaskCreateParams, TaskPatch, UpdateParams,
};
use captain_core::{Core, Ctx, TaskIntent, TaskPhase};

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-24T03:30:00.000Z")
}

fn create(core: &mut Core, title: &str) -> String {
    let p = TaskCreateParams {
        title: title.into(),
        phase: Some(TaskPhase::Approved),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task.id
}

fn done(core: &mut Core, id: &str) {
    let p = UpdateParams {
        id: id.into(),
        expect_version: core.task_get(id).unwrap().task.task.version,
        patch: TaskPatch {
            intent: Some(TaskIntent::Done),
            ..TaskPatch::default()
        },
    };
    core.task_update(&ctx(), &p).unwrap();
}

fn block(core: &mut Core, first: &str, then: &str, until_merged: bool) -> Option<bool> {
    let p = BlockParams {
        dep: AddDepParams {
            blocker_id: first.into(),
            blocked_id: then.into(),
        },
        until_merged,
    };
    core.task_block(&ctx(), &p).unwrap().result.dep.until_merged
}

fn ready(core: &Core, id: &str) -> bool {
    core.task_get(id).unwrap().task.ready
}

#[test]
fn the_second_waits_until_the_pr_of_the_first_is_merged() {
    let mut core = Core::open_in_memory().unwrap();
    let (first, then) = (create(&mut core, "login"), create(&mut core, "logout"));
    assert_eq!(block(&mut core, &first, &then, true), Some(true));
    done(&mut core, &first);
    assert!(!ready(&core, &then), "done, not merged");
    assert!(!core.waited_for_merge(&then).unwrap());
    let waits = core.deps_until_merged().unwrap();
    assert_eq!(waits.len(), 1);

    assert!(core.task_dep_merged(&ctx(), &waits[0]).unwrap().result);
    assert!(ready(&core, &then));
    assert!(core.waited_for_merge(&then).unwrap());
    assert!(core.deps_until_merged().unwrap().is_empty());
    let again = core.task_dep_merged(&ctx(), &waits[0]).unwrap();
    assert!(!again.result, "told once");
}

#[test]
fn a_plain_wait_can_become_one_for_the_merge_and_is_not_undone_by_a_plain_one() {
    let mut core = Core::open_in_memory().unwrap();
    let (first, then) = (create(&mut core, "login"), create(&mut core, "logout"));
    assert_eq!(block(&mut core, &first, &then, false), None);
    done(&mut core, &first);
    assert!(ready(&core, &then) && !core.waited_for_merge(&then).unwrap());
    assert_eq!(block(&mut core, &first, &then, true), Some(true));
    assert!(!ready(&core, &then));
    assert_eq!(block(&mut core, &first, &then, false), Some(true));
    assert!(!ready(&core, &then));
}

#[test]
fn the_event_log_gives_the_same_waits_again() {
    let mut core = Core::open_in_memory().unwrap();
    let (first, then) = (create(&mut core, "login"), create(&mut core, "logout"));
    block(&mut core, &first, &then, false);
    block(&mut core, &first, &then, true);
    let dep = core.deps_until_merged().unwrap().remove(0);
    core.task_dep_merged(&ctx(), &dep).unwrap();
    assert_eq!(core.check_state().unwrap().replay, Vec::<String>::new());
}
