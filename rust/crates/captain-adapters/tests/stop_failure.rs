//! `StopFailure` as Claude Code documents and sends it: the type in `error`, what its terminal shows
//! in `last_assistant_message`. The goldens cover the shape older versions sent.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use captain_adapters::{
    Adapter, AgentEvent, ClaudeCode, ErrorKind, RawSignal, RunContext, RunState, SpawnSpec,
};
use serde_json::{Value, json};

fn error_of(data: Value) -> (ErrorKind, String, bool) {
    let g: Value = serde_json::from_str(include_str!("golden/claude-code.json")).unwrap();
    let spec: SpawnSpec = serde_json::from_value(g["specs"]["plainWorker"].clone()).unwrap();
    let cc = ClaudeCode::new();
    let plan = cc.plan(&spec).unwrap();
    let ctx = RunContext {
        run_id: "r_0123456789abcdef0123456789abcdef",
        state: RunState::Working,
        plan: &plan,
    };
    let raw = RawSignal::Hook {
        name: "StopFailure".into(),
        data,
    };
    match cc.translate(&raw, &ctx).pop().unwrap() {
        AgentEvent::Error {
            kind,
            message,
            retryable,
        } => (kind, message, retryable),
        e => panic!("{e:?}"),
    }
}

#[test]
fn a_model_claude_cannot_use_is_an_error_of_its_own_kind() {
    let said = "There's an issue with the selected model (gpt-9). It may not exist or you may not have access to it.";
    // The words decide too: whatever type a version gives it.
    for error in ["model_not_found", "invalid_request", "unknown"] {
        let got = error_of(json!({"error": error, "last_assistant_message": said}));
        assert_eq!(got, (ErrorKind::Model, said.into(), false), "{error}");
    }
}

#[test]
fn the_type_decides_and_the_shown_words_are_kept() {
    for (error, kind, retryable) in [
        ("rate_limit", ErrorKind::RateLimit, true),
        ("server_error", ErrorKind::Api, true),
        ("billing_error", ErrorKind::Auth, false),
        ("max_output_tokens", ErrorKind::Other, false),
    ] {
        let got = error_of(json!({"error": error, "last_assistant_message": "It broke"}));
        assert_eq!(got, (kind, "It broke".into(), retryable), "{error}");
    }
    let bare = error_of(json!({"error": "rate_limit", "error_details": "429 Too Many Requests"}));
    assert_eq!(bare.1, "429 Too Many Requests");
}
