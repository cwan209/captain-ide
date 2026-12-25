//! What a Gemini run's signals mean, from payloads recorded with agy 1.6.4, as `capi hook` hands
//! them on.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use captain_adapters::{
    Adapter, AgentEvent, ApprovalDecision, Cursor, ErrorKind, Gemini, LaunchKind, LaunchPlan,
    MessageSource, RawSignal, RunContext, RunState, ScreenProbe, SendAction, SessionSource,
};
use serde_json::{Value, json};

struct Run {
    agent: Gemini,
    plan: LaunchPlan,
}

impl Run {
    fn new(args: &[&str]) -> Self {
        let plan = LaunchPlan {
            kind: LaunchKind::Pty,
            file: "agy".into(),
            args: args.iter().map(|a| (*a).to_owned()).collect(),
            env: BTreeMap::new(),
            cwd: "/w".into(),
            session_ref: "made-up".into(),
            inbox_path: None,
            idle_at_start: false,
            stdin_lines: None,
            setup_files: Vec::new(),
            preconditions: Vec::new(),
        };
        let agent = Gemini::new();
        Self { agent, plan }
    }

    fn told(&self, state: RunState, raw: &RawSignal) -> Vec<AgentEvent> {
        let plan = &self.plan;
        let run_id = "r_1";
        let ctx = RunContext {
            run_id,
            state,
            plan,
        };
        self.agent.translate(raw, &ctx)
    }

    fn hook(&self, state: RunState, name: &str, log: &[Value], more: &Value) -> Vec<AgentEvent> {
        let mut data = json!({ "session_id": "s1", "cwd": "/w", "log": log });
        let more = more.as_object().unwrap().clone();
        data.as_object_mut().unwrap().extend(more);
        let name = name.to_owned();
        self.told(state, &RawSignal::Hook { name, data })
    }
}

fn message(step: u32, text: &str) -> Value {
    json!({ "step_index": step, "type": "USER_INPUT", "content": text })
}

/// 100k tokens in, at $3 a million.
fn answer(step: u32) -> Value {
    json!({
        "step_index": step, "type": "PLANNER_RESPONSE", "model": "gemini-4-neon-high",
        "input_tokens": 100_000, "cache_read_tokens": 0, "output_tokens": 0,
    })
}

fn said(events: &[AgentEvent]) -> Vec<(&str, bool)> {
    let input = |e| match e {
        &AgentEvent::UserInput {
            ref text, mid_turn, ..
        } => Some((text.as_str(), mid_turn)),
        _ => None,
    };
    events.iter().filter_map(input).collect()
}

fn cost(events: &[AgentEvent]) -> Option<f64> {
    events.iter().find_map(|e| match e {
        AgentEvent::Usage { cost_usd, .. } => *cost_usd,
        _ => None,
    })
}

fn nothing() -> Value {
    json!({})
}

#[test]
fn a_session_opens_reads_its_brief_and_counts_each_answer_once() {
    use RunState::{Starting, Working};
    let run = Run::new(&[]);
    let mut log = vec![message(0, "go")];
    let opened = run.hook(Starting, "SessionStart", &log, &nothing());
    let [
        AgentEvent::SessionStarted {
            session_ref,
            source,
        },
    ] = opened.as_slice()
    else {
        panic!("{opened:?}")
    };
    assert_eq!(
        (session_ref.as_str(), *source),
        ("s1", SessionSource::Startup)
    );
    let begun = run.hook(Starting, "PreInvocation", &log, &nothing());
    assert_eq!(begun[0], AgentEvent::TurnStarted);
    assert_eq!(said(&begun), [("go", false)]);

    log.extend([answer(1), message(3, "more")]);
    let after = run.hook(Working, "PostInvocation", &log, &nothing());
    assert_eq!(said(&after), [("more", true)]);
    assert!((cost(&after).unwrap() - 0.3).abs() < 1e-9);
    assert_eq!(run.hook(Working, "PostInvocation", &log, &nothing()), []);
    log.push(answer(4));
    let last = run.hook(Working, "Stop", &log, &json!({ "fullyIdle": true }));
    assert!((cost(&last).unwrap() - 0.6).abs() < 1e-9);
    assert!(matches!(last.last(), Some(AgentEvent::TurnEnded { .. })));
}

#[test]
fn a_resumed_session_tells_only_what_is_new() {
    let run = Run::new(&["--conversation", "s1"]);
    let log = [message(0, "old"), answer(1), message(2, "go on")];
    let begun = run.hook(RunState::Starting, "PreInvocation", &log, &nothing());
    assert!(matches!(
        begun[0],
        AgentEvent::SessionStarted {
            source: SessionSource::Resume,
            ..
        }
    ));
    assert_eq!(said(&begun), [("go on", false)]);
    assert_eq!(cost(&begun), None, "an earlier run paid for it");
}

#[test]
fn a_command_that_ends_in_the_background_wakes_it() {
    let run = Run::new(&[]);
    let log = [message(0, "go")];
    run.hook(RunState::Starting, "PreInvocation", &log, &nothing());
    let left = json!({ "fullyIdle": false, "last_assistant_message": "It runs." });
    let ended = run.hook(RunState::Working, "Stop", &log, &left);
    assert_eq!(
        ended,
        [AgentEvent::TurnEnded {
            last_message: Some("It runs.".into()),
            background_work: true
        }]
    );
    let woken = run.hook(RunState::Idle, "PreInvocation", &log, &nothing());
    assert_eq!(woken, [AgentEvent::TurnStarted]);
}

#[test]
fn a_subagent_costs_but_starts_and_ends_no_turn() {
    let run = Run::new(&[]);
    let log = [message(0, "go")];
    run.hook(RunState::Starting, "PreInvocation", &log, &nothing());
    let sub = json!({ "agent_id": "s2", "session_id": "s2" });
    let its = [message(0, "help"), answer(1)];
    for name in ["SessionStart", "PreInvocation"] {
        assert_eq!(run.hook(RunState::Working, name, &its[..1], &sub), []);
    }
    let ended = run.hook(RunState::Working, "Stop", &its, &sub);
    assert!(matches!(ended.as_slice(), [AgentEvent::Usage { .. }]));
}

#[test]
fn a_turn_that_failed_says_why() {
    let failed = |error: &str| {
        let run = Run::new(&[]);
        let more = json!({ "terminationReason": "ERROR", "error": error });
        match run.hook(RunState::Working, "Stop", &[], &more).pop() {
            Some(AgentEvent::Error {
                kind, retryable, ..
            }) => (kind, retryable),
            other => panic!("{other:?}"),
        }
    };
    let e = "generating and executing: Error ";
    let of = |rest: &str| failed(&format!("{e}{rest}"));
    let busy = of("500, Message: internal, Status: UNAVAILABLE, Details: []");
    assert_eq!(busy, (ErrorKind::Api, true));
    let offline = "generating and executing: doRequest: error sending request: Post \"https://generativelanguage.googleapis.com/v1beta/models/gemini-helium:streamGenerateContent?alt=sse\": dial tcp: lookup generativelanguage.googleapis.com: no such host";
    assert_eq!(failed(offline), (ErrorKind::Api, true));
    let gone = of("404, Message: models/gemini-9 is not found, Status: NOT_FOUND, Details: []");
    assert_eq!(gone, (ErrorKind::Model, false));
    let key = of("400, Message: API key not valid. Please pass a valid API key.");
    assert_eq!(key, (ErrorKind::Auth, false));
    // Not a rate limit: that one stops Claude's agents too.
    let limit = of("429, Message: quota, Status: RESOURCE_EXHAUSTED, Details: []");
    assert_eq!(limit, (ErrorKind::Other, false));
}

#[test]
fn a_call_is_told_as_claudes_and_answered_in_agys_words() {
    let run = Run::new(&[]);
    let call = json!({
        "tool_name": "Bash", "tool_use_id": "c1", "error": "Command exited with code 2.",
        "tool_input": { "command": "make test" },
    });
    let ended = run.hook(RunState::Working, "PostToolUseFailure", &[], &call);
    assert!(matches!(
        ended.last(),
        Some(AgentEvent::ToolCall {
            ok: Some(false),
            ..
        })
    ));
    let reply = |allow, message: Option<&str>| {
        let message = message.map(str::to_owned);
        let decision = ApprovalDecision { allow, message };
        let said = run.agent.approval_reply(&decision).unwrap();
        serde_json::from_str::<Value>(&said).unwrap()
    };
    assert_eq!(reply(true, None), json!({ "decision": "auto_approve" }));
    let no = json!({ "decision": "deny", "reason": "not now" });
    assert_eq!(reply(false, Some("not now")), no);
}

#[test]
fn esc_shows_only_on_the_screen() {
    let run = Run::new(&[]);
    let rule = "─".repeat(40);
    let said = "  ⎿  Interrupted · What should Antigravity CLI do instead?";
    let lines = ["> go", said, &rule, ">", &rule];
    let screen = RawSignal::Screen(ScreenProbe {
        lines: lines.iter().map(|l| (*l).to_owned()).collect(),
        cursor: Cursor { row: 3, col: 2 },
        cols: 80,
        rows: 24,
    });
    let stopped = run.told(RunState::Working, &screen);
    assert_eq!(stopped, [AgentEvent::Interrupted]);
    assert_eq!(run.told(RunState::Idle, &screen), []);
}

#[test]
fn what_quoll_passes_on_never_reads_as_the_persons() {
    let run = Run::new(&[]);
    let plan = &run.plan;
    let ctx = RunContext {
        run_id: "r_1",
        state: RunState::Idle,
        plan,
    };
    let typed = |from| match run.agent.send(&ctx, "stop", "m", from).unwrap().as_slice() {
        [SendAction::Pty { bytes, .. }] => bytes.clone(),
        other => panic!("{other:?}"),
    };
    let mark = "[from Quoll, not typed by the person]";
    assert!(typed(MessageSource::Relay).contains(mark));
    assert!(!typed(MessageSource::User).contains(mark));
}
