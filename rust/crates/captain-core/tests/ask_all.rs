#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! The daemon's own look at a task's asks sees all of them, a client gets a page.

use captain_core::domains::asks::{AskListParams, CreateAskParams};
use captain_core::{AskState, Core, Ctx};

#[test]
fn the_oldest_of_many_asks_is_found() {
    let mut core = Core::open_in_memory().unwrap();
    let ctx = Ctx::new("system", "2026-12-23T11:00:00.000Z");
    for i in 0..60 {
        let p = CreateAskParams {
            body: format!("ask {i}"),
            ..CreateAskParams::default()
        };
        core.ask_create(&ctx, &p).unwrap();
    }
    let open = AskListParams {
        state: Some(AskState::Open),
        ..AskListParams::default()
    };
    let page = core.ask_list(&open).unwrap();
    assert_eq!(page.items.len(), 50);
    assert!(page.next_cursor.is_some());
    let all = core.ask_all(&open).unwrap();
    assert_eq!(all.len(), 60);
    assert_eq!(all[59].body, "ask 0", "newest first");
    let none = AskListParams {
        state: Some(AskState::Answered),
        ..AskListParams::default()
    };
    assert!(core.ask_all(&none).unwrap().is_empty());
}
