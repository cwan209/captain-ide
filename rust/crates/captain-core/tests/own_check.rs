#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Which tasks a verifier checks (protocol 1.78): what leaves the tree, what the leader marked, and
//! everything where the person wants it.

use captain_core::domains::tasks::{TaskCreateParams, TaskPatch, UpdateParams};
use captain_core::{Core, Ctx, Task, TaskVerify};

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-25T05:00:00.000Z")
}

fn new_task(core: &mut Core, title: &str, parent: Option<&Task>) -> Task {
    let p = TaskCreateParams {
        title: title.into(),
        parent_id: parent.map(|t| t.id.clone()),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task
}

fn set(core: &mut Core, task: &Task, patch: TaskPatch) {
    let p = UpdateParams {
        id: task.id.clone(),
        expect_version: core.task_get(&task.id).unwrap().task.task.version,
        patch,
    };
    core.task_update(&ctx(), &p).unwrap();
}

fn mark(core: &mut Core, task: &Task, verify: TaskVerify) {
    let patch = TaskPatch {
        verify: Some(verify),
        ..TaskPatch::default()
    };
    set(core, task, patch);
}

fn checked(core: &Core, every: bool) -> Vec<String> {
    let nodes = core.task_nodes().unwrap();
    let mut out: Vec<String> = nodes
        .values()
        .filter(|n| core.has_own_check(&n.task, every).unwrap())
        .map(|n| n.task.title.clone())
        .collect();
    out.sort();
    out
}

#[test]
fn the_main_task_the_marked_ones_or_all() {
    let mut core = Core::open_in_memory().unwrap();
    let root = new_task(&mut core, "root", None);
    let part = new_task(&mut core, "part", Some(&root));
    let login = new_task(&mut core, "login", Some(&part));
    new_task(&mut core, "page", Some(&part));
    let wire = serde_json::to_value(core.task_get(&root.id).unwrap().task).unwrap();
    assert!(wire.get("verify").is_none(), "{wire}");
    assert_eq!(checked(&core, false), ["root"]);

    mark(&mut core, &login, TaskVerify::Own);
    assert_eq!(checked(&core, false), ["login", "root"]);
    let md = core.plan_get(&root.id).unwrap().markdown;
    assert_eq!(md.matches("checked by itself").count(), 1, "{md}");

    let all = ["login", "page", "part", "root"];
    assert_eq!(checked(&core, true), all);
    // The person's choice for this tree goes before the repository's.
    mark(&mut core, &root, TaskVerify::Key);
    assert_eq!(checked(&core, true), ["login", "root"]);
    mark(&mut core, &root, TaskVerify::All);
    assert_eq!(checked(&core, false), all);
    let state = core.check_state().unwrap();
    assert!(state.replay.is_empty(), "{:?}", state.replay);
}

#[test]
fn a_task_with_a_pr_of_its_own_is_checked_before_it_goes_out() {
    let mut core = Core::open_in_memory().unwrap();
    let root = new_task(&mut core, "root", None);
    let patch = TaskPatch {
        pr_per_subtask: Some(true),
        ..TaskPatch::default()
    };
    set(&mut core, &root, patch);
    let unit = new_task(&mut core, "unit", Some(&root));
    new_task(&mut core, "inside", Some(&unit));
    assert_eq!(checked(&core, false), ["root", "unit"]);
}
