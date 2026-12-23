//! `StopFailure` as Claude Code documents and sends it: the type in `error`, what its terminal shows
//! in `last_assistant_message`. The goldens cover the shape older versions sent.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use captain_adapters::{
    Adapter, AgentEvent, ClaudeCode, ErrorKind, RawSignal, RunContext, RunState, SpawnSpec,
};
use serde_json::{Value, json};

fn events_of(name: &str, data: Value) -> Vec<AgentEvent> {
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
        name: name.into(),
        data,
    };
    cc.translate(&raw, &ctx)
}

fn error_of(data: Value) -> (ErrorKind, String, bool) {
    match events_of("StopFailure", data).pop().unwrap() {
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

#[test]
fn the_status_line_says_when_a_used_up_limit_resets() {
    let resets = |limits: Value| {
        events_of("statusline", json!({"rate_limits": limits}))
            .into_iter()
            .find_map(|e| match e {
                AgentEvent::LimitUsedUp { resets_at } => Some(resets_at),
                _ => None,
            })
    };
    let limit = |pct: f64, at: i64| json!({"used_percentage": pct, "resets_at": at});
    assert_eq!(
        resets(json!({"five_hour": limit(100.0, 2000), "seven_day": limit(81.0, 9000)})),
        Some(2_000_000)
    );
    // Both are used up: it goes on when the later one resets.
    assert_eq!(
        resets(json!({"five_hour": limit(100.0, 2000), "seven_day": limit(100.0, 9000)})),
        Some(9_000_000)
    );
    assert_eq!(resets(json!({"five_hour": limit(99.0, 2000)})), None);
    assert_eq!(resets(json!({"five_hour": {"used_percentage": 100}})), None);
    assert_eq!(resets(json!("soon")), None);
}

/// As the hook says it in Claude Code 2.1.357, recorded against a server that failed each way.
#[test]
fn only_what_passes_by_itself_is_worth_another_try() {
    for (error, said, passes) in [
        ("server_error", "API Error: 529 Overloaded.", true),
        (
            "server_error",
            "API Error: Connection refused — a firewall or proxy may be blocking it (ECONNREFUSED)",
            true,
        ),
        (
            "unknown",
            "API Error: 400 messages.3: tool_use ids were found without tool_result blocks",
            false,
        ),
        (
            "max_output_tokens",
            "API Error: Claude's response exceeded the 128000 output token maximum.",
            false,
        ),
        ("billing_error", "Credit balance is too low", false),
        (
            "authentication_failed",
            "API Error: 403 Your organization has disabled this",
            false,
        ),
    ] {
        let (_, _, got) = error_of(json!({"error": error, "last_assistant_message": said}));
        assert_eq!(got, passes, "{error}: {said}");
    }
}
