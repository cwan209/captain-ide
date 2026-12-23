//! What counts as a task's running worker (N5).
#![allow(clippy::unwrap_used)]

use captain_core::domains::runs::{CreateRunParams, TransitionParams, run_in_the_way};
use captain_core::{Core, Ctx, RunRole};
use serde_json::json;

fn ctx() -> Ctx {
    Ctx::new("user".to_owned(), "2026-12-22T00:00:00.000Z".to_owned())
}

fn params(task: &str, role: &str, n: usize) -> CreateRunParams {
    serde_json::from_value(json!({
        "taskId": task, "role": role, "adapter": "fake", "model": "haiku",
        "cwd": "/tmp", "runToken": format!("tok-{n:032}"), "logPath": "/tmp/x.log",
    }))
    .unwrap()
}

#[test]
fn only_an_unfinished_run_of_the_role_is_in_the_way() {
    let mut core = Core::open_in_memory().unwrap();
    let p = serde_json::from_value(json!({"title": "t"})).unwrap();
    let task = core.task_create(&ctx(), &p).unwrap().result.task.id;
    let mut n = 0;
    let mut add = |core: &mut Core, role: &str| {
        n += 1;
        core.run_create(&ctx(), &params(&task, role, n))
    };

    let leader = add(&mut core, "leader").unwrap().result.run.run.id;
    let err = core
        .check_role_free(&task, RunRole::Leader, true)
        .unwrap_err();
    assert_eq!(run_in_the_way(&err), Some(leader.as_str()));
    add(&mut core, "verifier").unwrap();
    core.check_role_free(&task, RunRole::Worker, true).unwrap();
    core.check_role_free(&task, RunRole::Verifier, true)
        .unwrap();
    let first = add(&mut core, "worker").unwrap().result.run.run.id;
    let err = core
        .check_role_free(&task, RunRole::Worker, false)
        .unwrap_err();
    assert_eq!(run_in_the_way(&err), Some(first.as_str()));

    let end: TransitionParams =
        serde_json::from_value(json!({"id": first, "to": "killed", "confidence": "certain"}))
            .unwrap();
    core.run_transition(&ctx(), &end).unwrap();
    core.check_role_free(&task, RunRole::Worker, true).unwrap();
}
