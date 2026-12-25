//! What a Codex run's signals mean, from payloads recorded with codex-cli 0.180.0.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use captain_adapters::{
    Adapter, AgentEvent, Codex, Cursor, ErrorKind, LaunchKind, LaunchPlan, MessageSource,
    RawSignal, RunContext, RunState, ScreenProbe, SendAction, ToolStep,
};
use serde_json::{Value, json};

fn plan(idle_at_start: bool) -> LaunchPlan {
    LaunchPlan {
        kind: LaunchKind::Pty,
        file: "codex".into(),
        args: Vec::new(),
        env: BTreeMap::new(),
        cwd: "/w".into(),
        session_ref: "made-up".into(),
        inbox_path: None,
        idle_at_start,
        stdin_lines: None,
        setup_files: Vec::new(),
        preconditions: Vec::new(),
    }
}

fn told(raw: &RawSignal, state: RunState, plan: &LaunchPlan) -> Vec<AgentEvent> {
    let run_id = "r_1";
    Codex::new().translate(
        raw,
        &RunContext {
            run_id,
            state,
            plan,
        },
    )
}

fn hook(name: &str, extra: &Value) -> RawSignal {
    let mut data =
        json!({ "session_id": "s1", "thread_id": "s1", "cwd": "/w", "model": "gpt-6.2-sol" });
    let more = extra.as_object().unwrap().clone();
    data.as_object_mut().unwrap().extend(more);
    RawSignal::Hook {
        name: name.into(),
        data,
    }
}

fn working(name: &str, extra: &Value) -> Vec<AgentEvent> {
    told(&hook(name, extra), RunState::Working, &plan(false))
}

fn failed(attempt: u64, error: &str) -> Option<(ErrorKind, bool)> {
    let sent = json!({ "status": "failed", "attempt_number": attempt, "error": error });
    match working("PostModelRequest", &sent).as_slice() {
        [] => None,
        [
            AgentEvent::Error {
                kind,
                message,
                retryable,
            },
        ] => {
            assert_eq!(message, &format!("Codex: {error}"));
            Some((*kind, *retryable))
        }
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_turn_fails_with_its_last_try() {
    let busy = "We’re currently experiencing high demand, which may cause temporary errors.";
    assert_eq!(failed(1, busy), None);
    assert_eq!(failed(6, busy), Some((ErrorKind::Api, true)));
    let no_key = "unexpected status 401 Unauthorized: Incorrect API key";
    assert_eq!(failed(5, no_key), None);
    assert_eq!(failed(6, no_key), Some((ErrorKind::Auth, false)));
}

#[test]
fn an_error_that_no_try_mends_fails_the_turn_at_once() {
    // Not a rate limit: that one stops Claude's agents too.
    let limit = "You’ve hit your usage limit. Try again at 8:19 AM.";
    assert_eq!(failed(1, limit), Some((ErrorKind::Other, false)));
    let gone = "Your access token could not be refreshed. Please sign in again.";
    assert_eq!(failed(1, gone), Some((ErrorKind::Auth, false)));
    let model = "The 'gpt-9' model is not supported when using Codex with a ChatGPT account.";
    assert_eq!(failed(1, model), Some((ErrorKind::Model, false)));
}

#[test]
fn a_request_tells_the_context_and_the_cost_so_far() {
    let codex = Codex::new();
    let plan = plan(false);
    let ctx = RunContext {
        run_id: "r_1",
        state: RunState::Working,
        plan: &plan,
    };
    let done = |more: &Value| {
        let mut extra = json!({
            "status": "completed",
            "token_usage": { "input_tokens": 49_000, "output_tokens": 1_000 },
        });
        let more = more.as_object().unwrap().clone();
        extra.as_object_mut().unwrap().extend(more);
        codex.translate(&hook("PostModelRequest", &extra), &ctx)
    };
    let cost = |event: &AgentEvent| match event {
        AgentEvent::Usage { cost_usd, .. } => cost_usd.map(|c| (c * 1000.0).round()),
        other => panic!("{other:?}"),
    };
    let first = done(&json!({}));
    let AgentEvent::Usage {
        ctx_tokens,
        ctx_pct,
        ..
    } = &first[0]
    else {
        panic!("{first:?}");
    };
    assert_eq!((*ctx_tokens, *ctx_pct), (Some(50_000), Some(10.0)));
    assert_eq!((cost(&first[0]), cost(&first[1])), (None, Some(108.0)));

    // A subagent costs money too; its context is its own.
    let sub = done(&json!({ "agent_id": "a" }));
    assert_eq!(sub.iter().map(cost).collect::<Vec<_>>(), [Some(216.0)]);

    let failed = json!({ "status": "failed", "attempt_number": 1, "error": "x", "agent_id": "a" });
    assert_eq!(working("PostModelRequest", &failed), []);
    assert_eq!(
        working("PostModelRequest", &json!({ "status": "cancelled" })),
        []
    );
}

#[test]
fn a_command_that_ended_is_not_called_a_success() {
    let ran = json!({
        "tool_name": "Bash",
        "tool_input": { "command": "cargo test" },
        "tool_response": "test result: FAILED",
    });
    let events = working("PostToolUse", &ran);
    let [AgentEvent::ToolCall { summary, ok, .. }] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!((summary.as_str(), *ok), ("Bash: cargo test", None));
    let step = |name| Codex::new().tool_step(&hook(name, &ran));
    assert_eq!(step("PreToolUse"), Some(ToolStep::TestsStart));
    assert_eq!(step("PostToolUse"), Some(ToolStep::Other));
}

#[test]
fn a_patch_is_an_edit_of_its_files() {
    let patch = "*** Begin Patch\n*** Add File: a.md\n+x\n*** Update File: src/b.rs\n*** End Patch";
    let sent = json!({
        "tool_name": "apply_patch",
        "tool_input": { "command": patch },
        "tool_response": "Success",
    });
    let events = working("PostToolUse", &sent);
    let [
        AgentEvent::ToolCall {
            name,
            summary,
            refs,
            ..
        },
    ] = events.as_slice()
    else {
        panic!("{events:?}");
    };
    assert_eq!(
        (name.as_str(), summary.as_str()),
        ("Edit", "Edit: a.md, src/b.rs")
    );
    assert_eq!(refs.as_ref().unwrap()[1].value, "/w/src/b.rs");
    let step = Codex::new().tool_step(&hook("PostToolUse", &sent));
    assert_eq!(step, Some(ToolStep::Edit));
}

#[test]
fn started_without_a_message_it_is_up_once_its_prompt_is_free() {
    let rule = "────────────────";
    let screen = RawSignal::Screen(ScreenProbe {
        lines: vec![
            rule.into(),
            "› Ask Codex to do anything".into(),
            rule.into(),
        ],
        cursor: Cursor { row: 1, col: 2 },
        cols: 80,
        rows: 24,
    });
    let starting = told(&screen, RunState::Starting, &plan(true));
    assert!(matches!(
        starting.as_slice(),
        [AgentEvent::SessionStarted { session_ref, .. }] if session_ref == "made-up"
    ));
    assert_eq!(told(&screen, RunState::Starting, &plan(false)), []);
    assert_eq!(told(&screen, RunState::Idle, &plan(true)), []);
}

#[test]
fn only_the_persons_words_pass_as_theirs() {
    let plan = plan(false);
    let ctx = RunContext {
        run_id: "r_1",
        state: RunState::Idle,
        plan: &plan,
    };
    let typed = |from| {
        let sent = Codex::new().send(&ctx, "go on", "m_1", from).unwrap();
        let [
            SendAction::Pty {
                bytes,
                require_input_prompt: true,
            },
        ] = sent.as_slice()
        else {
            panic!("{sent:?}");
        };
        bytes.clone()
    };
    assert_eq!(typed(MessageSource::User), "\u{1b}[200~go on\u{1b}[201~\r");
    assert!(typed(MessageSource::Relay).contains("[from Quoll, not typed by the person]\ngo on"));
}

/// Codex 0.169 has no hook for a request that failed, and the last attempt may come sooner than
/// Quoll knows: the log says of the turn that it failed.
#[test]
fn a_turn_that_failed_is_read_in_the_log() {
    let log = RawSignal::Log(
        concat!(
            r#"{"timestamp":"2026-12-25T14:31:29.197Z","type":"event_msg","payload":{"type":"task_started"}}"#,
            "\n",
            r#"{"timestamp":"2026-12-25T14:32:02.619Z","type":"event_msg","payload":{"type":"task_complete","last_agent_message":null,"error":{"message":"unexpected status 401 Unauthorized: bad key"}}}"#,
            "\n",
        )
        .to_owned(),
    );
    let events = told(&log, RunState::Working, &plan(false));
    let [AgentEvent::Error { kind, message, .. }] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(*kind, ErrorKind::Auth);
    assert_eq!(
        message,
        "Codex: unexpected status 401 Unauthorized: bad key"
    );
    // A hook told it already.
    assert_eq!(told(&log, RunState::Errored, &plan(false)), []);
}
