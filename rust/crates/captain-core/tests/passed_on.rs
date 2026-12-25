#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! What a task leaves for those that wait on it (Luke 12/25: the closing words are for a person).

use captain_core::domains::tasks::{BlockParams, LogParams, TaskCreateParams};
use captain_core::{Core, Ctx};
use serde_json::json;

fn at() -> Ctx {
    Ctx::new("captain", "2026-12-25T12:00:00.000Z".to_owned())
}

fn task(core: &mut Core, title: &str, parent: Option<&str>) -> String {
    let p = TaskCreateParams {
        title: title.into(),
        parent_id: parent.map(str::to_owned),
        ..TaskCreateParams::default()
    };
    core.task_create(&at(), &p).unwrap().result.task.id
}

fn log(core: &mut Core, id: &str, text: &str) {
    let p: LogParams =
        serde_json::from_value(json!({"id": id, "kind": "note", "text": text})).unwrap();
    core.task_log(&at(), &p).unwrap();
}

fn block(core: &mut Core, first: &str, then: &str) {
    let p: BlockParams =
        serde_json::from_value(json!({"blockerId": first, "blockedId": then})).unwrap();
    core.task_block(&at(), &p).unwrap();
}

/// Below the one it waited on, and through the one above it: both count.
#[test]
fn the_next_task_is_given_what_was_left_for_it() {
    let mut core = Core::open_in_memory().unwrap();
    let root = task(&mut core, "Site", None);
    let base = task(&mut core, "Base", Some(&root));
    let tables = task(&mut core, "Tables", Some(&base));
    let pages = task(&mut core, "Pages", Some(&root));
    let login = task(&mut core, "Login", Some(&pages));
    let other = task(&mut core, "Other", Some(&root));
    assert_eq!(core.task_passes_on(&tables).unwrap(), None);
    block(&mut core, &base, &pages);

    let told = core.task_passes_on(&tables).unwrap().unwrap();
    assert!(told.contains("- Pages\n"), "{told}");
    assert!(
        told.contains(&format!("capi task log {tables} --kind note")),
        "{told}"
    );
    assert_eq!(core.task_passes_on(&login).unwrap(), None);

    log(&mut core, &tables, "an ordinary note");
    log(
        &mut core,
        &tables,
        "For the next tasks: open the database with `getDb()`.",
    );
    let brief = core.task_brief(&login).unwrap().brief;
    assert!(
        brief.contains("## Left for you")
            && brief.contains("- Tables: open the database with `getDb()`."),
        "{brief}"
    );
    assert!(!brief.contains("ordinary"), "{brief}");
    let brief = core.task_brief(&other).unwrap().brief;
    assert!(!brief.contains("Left for you"), "{brief}");
}
