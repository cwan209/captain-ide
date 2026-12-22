#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! One PR per subtask (protocol 1.41): a choice of the top-level task, made before any subtask has
//! a branch, shown in the plan the person approves.

use captain_core::domains::tasks::{TaskCreateParams, TaskPatch, UpdateParams};
use captain_core::domains::worktrees::RecordWorktreeParams;
use captain_core::{Core, Ctx, Task};

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-22T05:00:00.000Z")
}

fn new_task(core: &mut Core, title: &str, parent: Option<&Task>, pr: Option<bool>) -> Task {
    let p = TaskCreateParams {
        title: title.into(),
        parent_id: parent.map(|t| t.id.clone()),
        pr_per_subtask: pr,
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task
}

fn set(core: &mut Core, id: &str, on: bool) -> captain_core::Result<Task> {
    let version = core.task_get(id).unwrap().task.task.version;
    let p = UpdateParams {
        id: id.to_owned(),
        expect_version: version,
        patch: TaskPatch {
            pr_per_subtask: Some(on),
            ..TaskPatch::default()
        },
    };
    core.task_update(&ctx(), &p).map(|o| o.result.task)
}

fn branch(core: &mut Core, task: &str) {
    let p = RecordWorktreeParams {
        task_id: task.to_owned(),
        repo: "/repo".into(),
        path: format!("/wt/{task}"),
        branch: format!("captain/{task}"),
        base_sha: "0".repeat(40),
    };
    core.worktree_record(&ctx(), &p).unwrap();
}

#[test]
fn off_the_wire_until_chosen_then_both_ways_and_in_the_plan() {
    let mut core = Core::open_in_memory().unwrap();
    let root = new_task(&mut core, "root", None, None);
    new_task(&mut core, "a", Some(&root), None);
    let wire = serde_json::to_value(core.task_get(&root.id).unwrap().task).unwrap();
    assert!(wire.get("prPerSubtask").is_none(), "{wire}");
    let plan = |core: &Core| core.plan_get(&root.id).unwrap().markdown;
    assert!(!plan(&core).contains("One draft PR per task"));

    // Its leader already runs in the root's worktree while it writes the plan.
    branch(&mut core, &root.id);
    assert_eq!(
        set(&mut core, &root.id, true).unwrap().pr_per_subtask,
        Some(true)
    );
    assert_eq!(
        core.task_get(&root.id).unwrap().task.task.pr_per_subtask,
        Some(true)
    );
    let md = plan(&core);
    let says = md.find("The plan as a whole opens no PR.").unwrap();
    assert!(says < md.find("## Tasks").unwrap(), "{md}");
    assert_eq!(
        set(&mut core, &root.id, false).unwrap().pr_per_subtask,
        Some(false)
    );
    assert!(!plan(&core).contains("One draft PR per task"));
    let state = core.check_state().unwrap();
    assert!(state.replay.is_empty(), "{:?}", state.replay);
}

#[test]
fn only_a_top_level_task_in_a_repository_chooses_and_only_before_subtasks_have_branches() {
    let mut core = Core::open_in_memory().unwrap();
    let root = new_task(&mut core, "root", None, Some(true));
    assert_eq!(root.pr_per_subtask, Some(true));
    let sub = new_task(&mut core, "a", Some(&root), None);
    let e = set(&mut core, &sub.id, true).unwrap_err();
    assert!(e.to_string().contains("top-level"), "{e}");
    branch(&mut core, &sub.id);
    let e = set(&mut core, &root.id, false).unwrap_err();
    assert!(e.to_string().contains("already have branches"), "{e}");

    let p = TaskCreateParams {
        title: "research".into(),
        no_repo: Some(true),
        pr_per_subtask: Some(true),
        ..TaskCreateParams::default()
    };
    let e = core.task_create(&ctx(), &p).unwrap_err();
    assert!(e.to_string().contains("has no PRs"), "{e}");
}
