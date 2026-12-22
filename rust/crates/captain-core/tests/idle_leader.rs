#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A leader started by hand on an approved task without subtasks sits at its prompt once its turn is
//! over. The task read "running" for as long as that terminal stayed open (left over from Y2, 12/22).

use captain_core::domains::tasks::TaskCreateParams;
use captain_core::{Core, Ctx, DisplayState, RunState, TaskPhase};
use serde_json::json;

fn ctx() -> Ctx {
    Ctx::new("system", "2026-12-22T19:00:00.000Z")
}

fn task(core: &mut Core, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: "t".into(),
        parent_id: parent.map(str::to_owned),
        phase: Some(TaskPhase::Approved),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task.id
}

#[test]
fn a_childless_task_whose_leader_idles_is_not_running() {
    let mut core = Core::open_in_memory().unwrap();
    let id = task(&mut core, None);
    let p = serde_json::from_value(json!({
        "taskId": id, "role": "leader", "adapter": "claude-code", "model": "opus", "cwd": "/wt",
        "runToken": "0123456789abcdef-idle-leader", "logPath": "/l",
    }))
    .unwrap();
    let run = core.run_create(&ctx(), &p).unwrap().result.run.run.id;
    let to = |core: &mut Core, s: RunState| {
        let p = serde_json::from_value(
            json!({"id": run, "to": s, "confidence": "certain", "signal": "test"}),
        )
        .unwrap();
        core.run_transition(&ctx(), &p).unwrap();
        core.task_get(&id).unwrap().task
    };
    to(&mut core, RunState::Starting);
    let shown = to(&mut core, RunState::Working);
    assert_eq!(shown.display_state, DisplayState::Running);
    let idle = to(&mut core, RunState::Idle);
    assert_eq!(idle.display_state, DisplayState::Todo);
    assert!(!idle.ready, "the scheduler puts no worker beside it");
    assert_eq!(idle.current_run_id.as_ref(), Some(&run));

    // With subtasks it leads a tree at work, also between its turns.
    task(&mut core, Some(&id));
    let leads = core.task_get(&id).unwrap().task;
    assert_eq!(leads.display_state, DisplayState::Running);
}
