#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Suggested answers on an ask (protocol 1.29): stored, read back, off the wire when absent.

use captain_core::domains::asks::{AnswerParams, CreateAskParams};
use captain_core::{Core, Ctx};

fn ctx() -> Ctx {
    Ctx::new("captain", "2026-12-21T06:00:00.000Z")
}

#[test]
fn options_round_trip_and_survive_an_answer() {
    let mut core = Core::open_in_memory().unwrap();
    let p = CreateAskParams {
        body: "Postgres or SQLite?".into(),
        options: vec![" Postgres ".into(), "SQLite".into()],
        ..CreateAskParams::default()
    };
    let ask = core.ask_create(&ctx(), &p).unwrap().result.ask;
    assert_eq!(ask.options, ["Postgres", "SQLite"]);
    let read = core.ask_get(&ask.id).unwrap().ask;
    assert_eq!(read.options, ["Postgres", "SQLite"]);
    let a = AnswerParams {
        id: ask.id.clone(),
        text: "SQLite".into(),
    };
    let answered = core.ask_answer(&ctx(), &a).unwrap().result.ask;
    assert_eq!(answered.options, ["Postgres", "SQLite"]);
    assert_eq!(answered.answer.as_deref(), Some("SQLite"));
    // The event log rebuilds them too (it could not store a list in the column).
    let state = core.check_state().unwrap();
    assert!(state.replay.is_empty(), "{:?}", state.replay);
}

#[test]
fn an_ask_without_options_leaves_the_field_off() {
    let mut core = Core::open_in_memory().unwrap();
    let p = CreateAskParams {
        body: "Anything?".into(),
        ..CreateAskParams::default()
    };
    let ask = core.ask_create(&ctx(), &p).unwrap().result.ask;
    assert!(ask.options.is_empty());
    let wire = serde_json::to_value(core.ask_get(&ask.id).unwrap().ask).unwrap();
    assert!(wire.get("options").is_none(), "{wire}");
}

/// 1.71: the option the asker goes on with is kept, and is one of the options.
#[test]
fn what_the_asker_goes_on_with_is_one_of_the_options() {
    let mut core = Core::open_in_memory().unwrap();
    let mut p = CreateAskParams {
        body: "One PR?".into(),
        options: vec!["One".into(), "Two".into()],
        goes_on_with: Some(" One ".into()),
        ..CreateAskParams::default()
    };
    let ask = core.ask_create(&ctx(), &p).unwrap().result.ask;
    let read = core.ask_get(&ask.id).unwrap().ask;
    assert_eq!(read.goes_on_with.as_deref(), Some("One"));
    let state = core.check_state().unwrap();
    assert!(state.replay.is_empty(), "{:?}", state.replay);
    p.goes_on_with = Some("Three".into());
    assert!(core.ask_create(&ctx(), &p).is_err());
}
