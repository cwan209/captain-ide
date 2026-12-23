#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Another program may hold the database for a moment (a backup tool, a `sqlite3` somebody left
//! open). A command waits for it: what the daemon cannot write, such as a run's end, is lost to it.

use std::sync::mpsc;
use std::time::Duration;

use captain_core::domains::tasks::TaskCreateParams;
use captain_core::{Core, Ctx, OpenOptions};
use rusqlite::Connection;

#[test]
fn a_command_waits_while_another_program_writes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("captain.db");
    let (mut core, _) = Core::open(&path, &OpenOptions::default()).unwrap();
    let (held, ready) = mpsc::channel();
    let other = std::thread::spawn(move || {
        let c = Connection::open(path).unwrap();
        c.execute_batch("BEGIN IMMEDIATE").unwrap();
        held.send(()).unwrap();
        std::thread::sleep(Duration::from_millis(300));
        c.execute_batch("ROLLBACK").unwrap();
    });
    ready.recv().unwrap();
    // The key is looked up first: a transaction that began by reading is not allowed to wait.
    let mut ctx = Ctx::new("user", "2026-12-23T00:00:00.000Z");
    ctx.idempotency_key = Some("k".into());
    let made = core.task_create(
        &ctx,
        &TaskCreateParams {
            title: "t".into(),
            ..TaskCreateParams::default()
        },
    );
    other.join().unwrap();
    assert_eq!(made.unwrap().result.task.title, "t");
}
