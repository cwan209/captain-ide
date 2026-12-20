#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `task.commits_changed` (protocol 1.27): clients showing a task's commits learn they changed.

use captain_core::domains::tasks::TaskCreateParams;
use captain_core::domains::worktrees::CommitsChangedParams;
use captain_core::{Core, Ctx};

#[test]
fn says_which_task_and_how_many() {
    let ctx = Ctx::new("system", "2026-12-20T03:00:00.000Z");
    let mut core = Core::open_in_memory().unwrap();
    let t = TaskCreateParams {
        title: "t".into(),
        ..TaskCreateParams::default()
    };
    let task = core.task_create(&ctx, &t).unwrap().result.task.id;
    let p = CommitsChangedParams {
        task_id: task.clone(),
        added: -2,
    };
    let out = core.task_commits_changed(&ctx, &p).unwrap();
    assert_eq!(out.events.len(), 1);
    assert_eq!(out.events[0].kind, "task.commits_changed");
    assert_eq!(out.events[0].entity, "task");
    assert_eq!(out.events[0].entity_id, task);
    assert_eq!(out.events[0].payload["added"], -2);
}
