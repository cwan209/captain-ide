#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
//! Why the daemon raised a card (protocol 1.50): stored, read back, off the wire when absent.

use captain_core::domains::asks::{AnswerParams, CreateAskParams};
use captain_core::{Core, Ctx};
use captain_protocol::AskReason;

fn ctx() -> Ctx {
    Ctx::new("system", "2026-12-23T06:00:00.000Z")
}

#[test]
fn a_reason_survives_an_answer_and_a_replay() {
    let mut core = Core::open_in_memory().unwrap();
    let p = CreateAskParams {
        body: "it does not merge".into(),
        reason: Some(AskReason::MergeConflict),
        ..CreateAskParams::default()
    };
    let ask = core.ask_create(&ctx(), &p).unwrap().result.ask;
    assert!(ask.is_for(AskReason::MergeConflict));
    assert!(!ask.is_for(AskReason::MergeFailed));
    let a = AnswerParams {
        id: ask.id.clone(),
        text: "drop b".into(),
    };
    core.ask_answer(&ctx(), &a).unwrap();
    let read = core.ask_get(&ask.id).unwrap().ask;
    assert_eq!(read.reason.as_deref(), Some("merge_conflict"));
    let state = core.check_state().unwrap();
    assert!(state.replay.is_empty(), "{:?}", state.replay);
}

#[test]
fn an_ask_without_a_reason_leaves_the_field_off() {
    let mut core = Core::open_in_memory().unwrap();
    let p = CreateAskParams {
        body: "Anything?".into(),
        ..CreateAskParams::default()
    };
    let ask = core.ask_create(&ctx(), &p).unwrap().result.ask;
    let wire = serde_json::to_value(core.ask_get(&ask.id).unwrap().ask).unwrap();
    assert!(wire.get("reason").is_none(), "{wire}");
}
