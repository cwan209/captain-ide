#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! `task_row`: one task without working out the state of all of them.

use captain_core::domains::tasks::TaskCreateParams;
use captain_core::{Core, Ctx};

#[test]
fn is_the_task_that_task_get_has() {
    let mut core = Core::open_in_memory().unwrap();
    let mut new = |title: &str, parent_id: Option<String>| {
        let p = TaskCreateParams {
            title: title.into(),
            parent_id,
            ..TaskCreateParams::default()
        };
        let ctx = Ctx::new("user", "2026-12-23T10:00:00.000Z");
        core.task_create(&ctx, &p).unwrap().result.task.id
    };
    let main = new("main", None);
    let sub = new("sub", Some(main.clone()));
    let row = core.task_row(&sub).unwrap();
    assert_eq!(row, core.task_get(&sub).unwrap().task.task);
    assert_eq!(row.parent_id, Some(main));
    // A shortened id works as everywhere else, and an unknown one fails the same way.
    let short = &sub[..sub.len() - 4];
    assert_eq!(core.task_row(short).unwrap().id, sub);
    let no = "t_00000000000070008000000000000000";
    assert_eq!(
        core.task_row(no).unwrap_err().to_string(),
        core.task_get(no).unwrap_err().to_string()
    );
}
