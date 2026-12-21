#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A worker that gave up sets its task blocked and then sits idle at its prompt. The task showed
//! "running" for as long as that terminal stayed open (Mac mini 12/22).

use captain_core::domains::runs::CreateRunParams;
use captain_core::domains::tasks::{TaskCreateParams, TaskPatch, UpdateParams};
use captain_core::{Core, Ctx, DisplayState, RunRole, RunState, TaskIntent, TaskPhase};

fn ctx() -> Ctx {
    Ctx::new("system", "2026-12-22T03:00:00.000Z")
}

#[test]
fn a_blocked_task_whose_worker_idles_shows_blocked() {
    let mut core = Core::open_in_memory().unwrap();
    let t = TaskCreateParams {
        title: "t".into(),
        phase: Some(TaskPhase::Approved),
        ..TaskCreateParams::default()
    };
    let task = core.task_create(&ctx(), &t).unwrap().result.task.id;
    let p = CreateRunParams {
        task_id: Some(task.clone()),
        role: RunRole::Worker,
        purpose: None,
        adapter: "claude-code".into(),
        model: "opus".into(),
        effort: None,
        cwd: "/wt".into(),
        session_ref: None,
        resumed_from: None,
        run_token: "0123456789abcdef-blocked-display".into(),
        log_path: "/l".into(),
        id: None,
        trial: None,
    };
    let run = core.run_create(&ctx(), &p).unwrap().result.run.run.id;
    let to = |core: &mut Core, s: RunState| {
        let p = serde_json::from_value(
            serde_json::json!({"id": run, "to": s, "confidence": "certain", "signal": "test"}),
        )
        .unwrap();
        core.run_transition(&ctx(), &p).unwrap();
        core.task_get(&task).unwrap().task.display_state
    };
    to(&mut core, RunState::Starting);
    to(&mut core, RunState::Working);
    assert_eq!(to(&mut core, RunState::Idle), DisplayState::Running);
    let p = UpdateParams {
        id: task.clone(),
        expect_version: core.task_get(&task).unwrap().task.task.version,
        patch: TaskPatch {
            intent: Some(TaskIntent::Blocked),
            ..TaskPatch::default()
        },
    };
    core.task_update(&ctx(), &p).unwrap();
    let shown = core.task_get(&task).unwrap().task.display_state;
    assert_eq!(shown, DisplayState::Blocked);
    // Told to go on, it works again.
    assert_eq!(to(&mut core, RunState::Working), DisplayState::Running);
}
