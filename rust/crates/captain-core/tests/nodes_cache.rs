#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The derived tasks are kept between writes (exploratory test, 12/23): never older than the database.

use std::sync::Arc;

use captain_core::domains::tasks::{TaskCreateParams, TaskPatch, UpdateParams};
use captain_core::{Core, Ctx, OpenOptions, TaskIntent};
use rusqlite::Connection;

fn ctx() -> Ctx {
    Ctx::new("user", "2026-12-23T05:00:00.000Z")
}

fn titled(title: &str) -> TaskCreateParams {
    TaskCreateParams {
        title: title.into(),
        ..TaskCreateParams::default()
    }
}

#[test]
fn reads_between_writes_share_one_and_each_write_shows() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captain.db");
    let (mut core, _) = Core::open(&path, &OpenOptions::default()).unwrap();
    let id = core
        .task_create(&ctx(), &titled("one"))
        .unwrap()
        .result
        .task
        .id;
    let first = core.task_nodes().unwrap();
    assert!(Arc::ptr_eq(&first, &core.task_nodes().unwrap()));

    let done = UpdateParams {
        id: id.clone(),
        expect_version: first[&id].task.version,
        patch: TaskPatch {
            intent: Some(TaskIntent::Done),
            ..TaskPatch::default()
        },
    };
    // Tried out and rolled back.
    let mut dry = ctx();
    dry.dry_run = true;
    core.task_update(&dry, &done).unwrap();
    assert_eq!(
        core.task_get(&id).unwrap().task.task.intent,
        TaskIntent::Todo
    );
    core.task_update(&ctx(), &done).unwrap();
    assert_eq!(
        core.task_get(&id).unwrap().task.task.intent,
        TaskIntent::Done
    );

    // Another program's write.
    let other = Connection::open(&path).unwrap();
    other
        .execute("UPDATE tasks SET title = 'two' WHERE id = ?1", [&id])
        .unwrap();
    assert_eq!(core.task_nodes().unwrap()[&id].task.title, "two");
    assert_eq!(first[&id].task.title, "one", "a reader keeps what it read");
}
