#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! What a leader slept through (§7.5): the daemon resumes it with a message only then.

use captain_core::domains::asks::{AnswerParams, DismissParams, RerouteParams};
use captain_core::domains::runs::{CreateRunParams, TransitionParams};
use captain_core::domains::tasks::{TaskCreateParams, TaskPatch, UpdateParams};
use captain_core::{
    AskKind, Confidence, Core, CreateAskParams, Ctx, Run, RunRole, RunState, TaskIntent,
};

const BEFORE: &str = "2026-12-22T10:00:00.000Z";
const TURN_END: &str = "2026-12-22T10:05:00.000Z";
const AFTER: &str = "2026-12-22T10:10:00.000Z";

fn task(core: &mut Core, title: &str, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: title.into(),
        parent_id: parent.map(str::to_owned),
        ..TaskCreateParams::default()
    };
    let out = core.task_create(&Ctx::new("user", BEFORE), &p).unwrap();
    out.result.task.id
}

fn run(core: &mut Core, task: &str, role: RunRole, from: Option<&Run>) -> Run {
    let n = core.last_seq().unwrap();
    let p: CreateRunParams = serde_json::from_value(serde_json::json!({
        "taskId": task, "role": role, "adapter": "fake", "model": "haiku", "cwd": "/tmp",
        "runToken": format!("tok-{n:032}"), "logPath": "/tmp/x.log", "resumedFrom": from.map(|r| &r.id),
    }))
    .unwrap();
    let out = core.run_create(&Ctx::new("system", BEFORE), &p).unwrap();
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
    core.run_transition(&Ctx::new("system", AFTER), &p).unwrap();
}

fn set(core: &mut Core, actor: &str, at: &str, id: &str, patch: TaskPatch) {
    let p = UpdateParams {
        id: id.into(),
        expect_version: core.task_get(id).unwrap().task.task.version,
        patch,
    };
    core.task_update(&Ctx::new(actor, at), &p).unwrap();
}

fn blocked() -> TaskPatch {
    TaskPatch {
        intent: Some(TaskIntent::Blocked),
        ..TaskPatch::default()
    }
}

fn ask(core: &mut Core, task: &str, route_to: &str, at: &str) -> String {
    let p = CreateAskParams {
        body: "which?".into(),
        task_id: Some(task.into()),
        kind: Some(AskKind::Question),
        route_to: Some(route_to.into()),
        ..CreateAskParams::default()
    };
    let out = core.ask_create(&Ctx::new("system", at), &p).unwrap();
    out.result.ask.id
}

struct Tree {
    core: Core,
    child: String,
    leader: Run,
}

fn tree() -> Tree {
    let mut core = Core::open_in_memory().unwrap();
    let root = task(&mut core, "root", None);
    let mid = task(&mut core, "mid", Some(&root));
    let child = task(&mut core, "child", Some(&mid));
    let leader = run(&mut core, &root, RunRole::Leader, None);
    Tree {
        core,
        child,
        leader,
    }
}

impl Tree {
    fn news(&self) -> bool {
        self.core.leader_has_news(&self.leader, TURN_END).unwrap()
    }
}

#[test]
fn work_that_moved_in_its_tree_is_news() {
    let mut t = tree();
    set(&mut t.core, "user", BEFORE, &t.child, blocked());
    assert!(!t.news(), "it heard that before its last turn ended");
    let retitled = TaskPatch {
        title: Some("other".into()),
        ..TaskPatch::default()
    };
    set(&mut t.core, "user", AFTER, &t.child, retitled);
    assert!(!t.news(), "leaders are not told of new titles");
    let todo = TaskPatch {
        intent: Some(TaskIntent::Todo),
        ..TaskPatch::default()
    };
    set(&mut t.core, "system", AFTER, &t.child, todo);
    assert!(t.news());
}

#[test]
fn its_own_changes_and_other_trees_are_not() {
    let mut t = tree();
    let me = format!("run:{}", t.leader.id);
    set(&mut t.core, &me, AFTER, &t.child, blocked());
    let other = task(&mut t.core, "other", None);
    set(&mut t.core, "user", AFTER, &other, blocked());
    assert!(!t.news());
}

#[test]
fn a_worker_the_restart_starts_again_is_no_news() {
    let mut t = tree();
    let id = run(&mut t.core, &t.child, RunRole::Worker, None).id;
    let never_started = TransitionParams {
        id,
        to: RunState::Killed,
        confidence: Confidence::Certain,
        signal: Some("reconciler:never_started".into()),
        exit_code: None,
    };
    t.core
        .run_transition(&Ctx::new("system", AFTER), &never_started)
        .unwrap();
    assert!(
        !t.news(),
        "its task goes on in a new run, as a cut one's does"
    );
}

#[test]
fn a_worker_that_ended_is_news_one_the_restart_cut_is_not() {
    let mut t = tree();
    let cut = run(&mut t.core, &t.child, RunRole::Worker, None);
    end(&mut t.core, &cut, RunState::Killed);
    assert!(t.news());

    let mut t = tree();
    let started = captain_core::StartedParams {
        id: run(&mut t.core, &t.child, RunRole::Worker, None).id,
        pid: 1,
        pgid: 1,
        sid: 1,
        pid_start: "x".into(),
        daemon_epoch: 1,
        session_ref: None,
    };
    let live = t
        .core
        .run_started(&Ctx::new("system", BEFORE), &started)
        .unwrap();
    end(&mut t.core, &live.result.run.run, RunState::Interrupted);
    assert!(!t.news());
}

#[test]
fn a_question_for_it_and_an_answer_are_news_the_restarts_own_moves_are_not() {
    let mut t = tree();
    let to_me = format!("leader:{}", t.leader.id);
    let system = Ctx::new("system", AFTER);
    // Moved here from the run it carries on, and closed by the daemon.
    let old = ask(&mut t.core, &t.child, "leader:old", BEFORE);
    let mv = RerouteParams {
        from: "leader:old".into(),
        to: to_me.clone(),
        reason: "resumed".into(),
    };
    t.core.ask_reroute(&system, &mv).unwrap();
    let close = DismissParams {
        id: old,
        reason: None,
    };
    t.core.ask_dismiss(&system, &close).unwrap();
    ask(&mut t.core, &t.child, "user", AFTER);
    assert!(!t.news());

    let mut asked = tree();
    let to_me = format!("leader:{}", asked.leader.id);
    ask(&mut asked.core, &asked.child, &to_me, AFTER);
    assert!(asked.news());

    let id = ask(&mut t.core, &t.child, "user", BEFORE);
    let answer = AnswerParams {
        id,
        text: "SQLite".into(),
    };
    t.core
        .ask_answer(&Ctx::new("user", AFTER), &answer)
        .unwrap();
    assert!(t.news());
}

#[test]
fn a_run_is_carried_on_over_several_restarts() {
    let mut t = tree();
    let root = t.leader.task_id.clone().unwrap();
    assert_eq!(
        t.core.run_carrying_on(&t.leader.id).unwrap().unwrap().id,
        t.leader.id
    );
    end(&mut t.core, &t.leader, RunState::Killed);
    assert!(t.core.run_carrying_on(&t.leader.id).unwrap().is_none());
    let second = run(&mut t.core, &root, RunRole::Leader, Some(&t.leader));
    end(&mut t.core, &second, RunState::Killed);
    let third = run(&mut t.core, &root, RunRole::Leader, Some(&second));
    run(&mut t.core, &root, RunRole::Leader, None);
    assert_eq!(
        t.core.run_carrying_on(&t.leader.id).unwrap().unwrap().id,
        third.id
    );
}
