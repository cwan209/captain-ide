#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A run's session goes on in a new run after every daemon restart (§7.5).

use captain_core::domains::runs::{CreateRunParams, TransitionParams};
use captain_core::domains::tasks::TaskCreateParams;
use captain_core::{Confidence, Core, Ctx, Run, RunRole, RunState};

const AT: &str = "2026-12-22T10:00:00.000Z";

fn run(core: &mut Core, task: &str, role: RunRole, from: Option<&Run>) -> Run {
    let n = core.last_seq().unwrap();
    let p: CreateRunParams = serde_json::from_value(serde_json::json!({
        "taskId": task, "role": role, "adapter": "fake", "model": "haiku", "cwd": "/tmp",
        "runToken": format!("tok-{n:032}"), "logPath": "/tmp/x.log", "resumedFrom": from.map(|r| &r.id),
    }))
    .unwrap();
    let out = core.run_create(&Ctx::new("system", AT), &p).unwrap();
    out.result.run.run
}

fn end(core: &mut Core, run: &Run, to: RunState) {
    let p = TransitionParams {
        id: run.id.clone(),
        to,
        confidence: Confidence::Certain,
        signal: None,
        exit_code: None,
    };
    core.run_transition(&Ctx::new("system", AT), &p).unwrap();
}

#[test]
fn a_run_is_carried_on_over_several_restarts() {
    let mut core = Core::open_in_memory().unwrap();
    let p = TaskCreateParams {
        title: "root".into(),
        ..TaskCreateParams::default()
    };
    let out = core.task_create(&Ctx::new("user", AT), &p).unwrap();
    let root = out.result.task.id;
    let first = run(&mut core, &root, RunRole::Leader, None);
    assert_eq!(
        core.run_carrying_on(&first.id).unwrap().unwrap().id,
        first.id
    );
    end(&mut core, &first, RunState::Killed);
    assert!(core.run_carrying_on(&first.id).unwrap().is_none());
    let second = run(&mut core, &root, RunRole::Leader, Some(&first));
    end(&mut core, &second, RunState::Killed);
    let third = run(&mut core, &root, RunRole::Leader, Some(&second));
    run(&mut core, &root, RunRole::Leader, None);
    assert_eq!(
        core.run_carrying_on(&first.id).unwrap().unwrap().id,
        third.id
    );
}
