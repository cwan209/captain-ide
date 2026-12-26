#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! A task can start on what another handed on, before that one is done (real plans, 12/26).

use captain_core::domains::runs::{CreateRunParams, StartedParams, TransitionParams};
use captain_core::domains::tasks::{
    AddDepParams, HandedOnParams, TaskCreateParams, TaskPatch, UpdateParams,
};
use captain_core::{Confidence, Core, Ctx, RunState, TaskIntent, TaskPhase};
use serde_json::json;

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-26T03:30:00.000Z")
}

fn create(core: &mut Core, title: &str, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: title.into(),
        parent_id: parent.map(str::to_owned),
        phase: Some(TaskPhase::Approved),
        ..TaskCreateParams::default()
    };
    core.task_create(&ctx(), &p).unwrap().result.task.id
}

fn set(core: &mut Core, id: &str, intent: TaskIntent) {
    let p = UpdateParams {
        id: id.into(),
        expect_version: core.task_row(id).unwrap().version,
        patch: TaskPatch {
            intent: Some(intent),
            ..TaskPatch::default()
        },
    };
    core.task_update(&ctx(), &p).unwrap();
}

fn waits(core: &mut Core, then: &str, first: &str) {
    let p = AddDepParams {
        blocker_id: first.into(),
        blocked_id: then.into(),
    };
    core.task_add_dep(&ctx(), &p).unwrap();
}

fn hand_on(core: &mut Core, id: &str, to: &[&str]) -> usize {
    let p = HandedOnParams {
        id: id.into(),
        to: to.iter().map(|t| (*t).to_owned()).collect(),
    };
    core.task_handed_on(&ctx(), &p).unwrap().result.len()
}

fn ready(core: &Core, id: &str) -> bool {
    core.task_get(id).unwrap().task.ready
}

fn work_on(core: &mut Core, task: &str) -> String {
    let p: CreateRunParams = serde_json::from_value(json!({
        "taskId": task, "role": "worker", "adapter": "fake", "model": "haiku",
        "cwd": "/tmp", "runToken": "t".repeat(36), "logPath": "/tmp/x.log",
    }))
    .unwrap();
    let id = core.run_create(&ctx(), &p).unwrap().result.run.run.id;
    let p = StartedParams {
        id: id.clone(),
        pid: 1,
        pgid: 1,
        sid: 1,
        pid_start: "x".into(),
        daemon_epoch: 1,
        session_ref: None,
    };
    core.run_started(&ctx(), &p).unwrap();
    let p = TransitionParams {
        id: id.clone(),
        to: RunState::Working,
        confidence: Confidence::Certain,
        signal: None,
        exit_code: None,
    };
    core.run_transition(&ctx(), &p).unwrap();
    id
}

/// "site" holds "engine", "page" and "last"; both others wait for the engine.
fn site(core: &mut Core) -> [String; 4] {
    let root = create(core, "site", None);
    let kids = ["engine", "page", "last"].map(|t| create(core, t, Some(&root)));
    let [engine, page, last] = kids;
    waits(core, &page, &engine);
    waits(core, &last, &engine);
    [root, engine, page, last]
}

#[test]
fn only_those_it_was_handed_to_start_and_the_log_gives_the_same() {
    let mut core = Core::open_in_memory().unwrap();
    let [_, engine, page, last] = site(&mut core);
    assert!(!ready(&core, &page));
    assert_eq!(hand_on(&mut core, &engine, &[&page]), 1);
    assert!(ready(&core, &page) && !ready(&core, &last));
    assert_eq!(hand_on(&mut core, &engine, &[&page]), 0, "once");
    let left = core.task_waiting_for(&engine).unwrap();
    assert_eq!(left.iter().map(|t| &t.id).collect::<Vec<_>>(), [&last]);
    set(&mut core, &engine, TaskIntent::Done);
    assert!(ready(&core, &last));
    assert_eq!(hand_on(&mut core, &engine, &[&last]), 0, "it is done");
    assert_eq!(core.check_state().unwrap().replay, Vec::<String>::new());
}

#[test]
fn a_task_that_waits_for_two_needs_both() {
    let mut core = Core::open_in_memory().unwrap();
    let [root, engine, page, _] = site(&mut core);
    let ground = create(&mut core, "ground", Some(&root));
    waits(&mut core, &page, &ground);
    hand_on(&mut core, &engine, &[&page]);
    assert!(!ready(&core, &page));
    hand_on(&mut core, &ground, &[&page]);
    assert!(ready(&core, &page));
}

#[test]
fn both_sides_are_told() {
    let mut core = Core::open_in_memory().unwrap();
    let [root, engine, page, _] = site(&mut core);
    let told = core.task_passes_on(&engine).unwrap().unwrap();
    assert!(
        told.contains("from your first commit") && told.contains("- page\n"),
        "{told}"
    );
    let before = core.task_brief(&page).unwrap().brief;
    assert!(!before.contains("still worked on"), "{before}");
    hand_on(&mut core, &engine, &[&page]);
    let brief = core.task_brief(&page).unwrap().brief;
    assert!(brief.contains("still worked on"), "{brief}");
    set(&mut core, &engine, TaskIntent::Done);
    let brief = core.task_brief(&page).unwrap().brief;
    assert!(!brief.contains("still worked on"), "{brief}");

    // Another tree has nothing to do with this one's branches.
    let other = create(&mut core, "other", None);
    waits(&mut core, &other, &root);
    let told = core.task_passes_on(&root).unwrap().unwrap();
    assert!(!told.contains("first commit"), "{told}");
}

/// Told to commit only when that would let something start: not while another task holds it up too.
#[test]
fn a_worker_is_known_by_what_waits_for_it_alone() {
    let mut core = Core::open_in_memory().unwrap();
    let [root, engine, page, last] = site(&mut core);
    let shop = create(&mut core, "shop", Some(&root));
    waits(&mut core, &last, &shop);
    let run = work_on(&mut core, &engine);
    let found = core.tasks_waited_for().unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!((&found[0].task, &found[0].run), (&engine, &run));
    let alone = |core: &Core| {
        let found = core.tasks_waited_for().unwrap();
        let titles = found[0].alone.iter().map(|(_, title)| title.clone());
        titles.collect::<Vec<_>>()
    };
    assert_eq!(alone(&core), ["page"]);
    hand_on(&mut core, &shop, &[&last]);
    assert_eq!(alone(&core), ["page", "last"]);
    hand_on(&mut core, &engine, &[&page, &last]);
    assert_eq!(core.tasks_waited_for().unwrap(), []);
}

/// A closing task handed over while one it builds on was still worked on (real run, 12/26).
#[test]
fn a_closing_task_is_too_early_while_the_rest_is_to_come() {
    let mut core = Core::open_in_memory().unwrap();
    let [root, engine, page, last] = site(&mut core);
    waits(&mut core, &last, &page);
    hand_on(&mut core, &engine, &[&page, &last]);
    hand_on(&mut core, &page, &[&last]);
    let early = |core: &Core, id: &str| core.task_too_early(id).unwrap();
    assert_eq!(early(&core, &last), ["engine", "page"]);
    assert!(early(&core, &page).is_empty(), "\"last\" waits for it");
    // What starts after the whole tree does not start sooner for it.
    let other = create(&mut core, "other", None);
    waits(&mut core, &other, &root);
    assert_eq!(early(&core, &last), ["engine", "page"]);

    set(&mut core, &page, TaskIntent::Blocked);
    assert_eq!(
        early(&core, &last),
        ["engine"],
        "a paused one holds nothing up"
    );
    set(&mut core, &engine, TaskIntent::Cancelled);
    assert!(early(&core, &last).is_empty());
    set(&mut core, &page, TaskIntent::Todo);
    assert_eq!(early(&core, &last), ["page"]);
    set(&mut core, &page, TaskIntent::Done);
    assert!(early(&core, &last).is_empty());
}
