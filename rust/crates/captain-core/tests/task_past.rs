#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The daemon's own look at a task's history sees its end; a client's page holds the oldest part.

use captain_core::domains::tasks::{HistoryParams, LogParams, TaskCreateParams};
use captain_core::{Core, Ctx};

#[test]
fn the_newest_entry_of_a_busy_task_is_found() {
    let mut core = Core::open_in_memory().unwrap();
    let ctx = Ctx::new("user", "2026-12-23T11:00:00.000Z");
    let p = TaskCreateParams {
        title: "busy".into(),
        ..TaskCreateParams::default()
    };
    let id = core.task_create(&ctx, &p).unwrap().result.task.id;
    for i in 0..120 {
        let p = LogParams {
            id: id.clone(),
            kind: "note".into(),
            text: format!("step {i}"),
        };
        core.task_log(&ctx, &p).unwrap();
    }
    let p = HistoryParams {
        id: id.clone(),
        limit: None,
        cursor: None,
    };
    let page = core.task_history(&p).unwrap();
    assert!(page.next_cursor.is_some());
    assert_eq!(page.items.last().unwrap().text, "note: step 98");
    let past = core.task_past(&id).unwrap();
    assert_eq!(past.len(), 121);
    assert_eq!(past[0].kind, "task.created");
    assert_eq!(past[120].text, "note: step 119");
}
