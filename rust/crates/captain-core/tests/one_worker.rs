//! What counts as a task's running worker (N5).
#![allow(clippy::unwrap_used)]

use captain_core::domains::runs::{CreateRunParams, TransitionParams, worker_in_the_way};
use captain_core::{Core, Ctx};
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
fn only_an_unfinished_worker_is_in_the_way() {
    let mut core = Core::open_in_memory().unwrap();
    let p = serde_json::from_value(json!({"title": "t"})).unwrap();
    let task = core.task_create(&ctx(), &p).unwrap().result.task.id;
    let mut n = 0;
    let mut add = |core: &mut Core, role: &str| {
        n += 1;
        core.run_create(&ctx(), &params(&task, role, n))
    };

    add(&mut core, "leader").unwrap();
    add(&mut core, "verifier").unwrap();
    core.check_no_worker(&task, true).unwrap();
    let first = add(&mut core, "worker").unwrap().result.run.run.id;
    let err = core.check_no_worker(&task, false).unwrap_err();
    assert_eq!(worker_in_the_way(&err), Some(first.as_str()));

    let end: TransitionParams =
        serde_json::from_value(json!({"id": first, "to": "killed", "confidence": "certain"}))
            .unwrap();
    core.run_transition(&ctx(), &end).unwrap();
    core.check_no_worker(&task, true).unwrap();
}
