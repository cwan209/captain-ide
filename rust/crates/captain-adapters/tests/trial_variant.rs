//! Rust-only additions for model trials (§21.2, M5): a worker can run headless with a budget cap,
//! and a budget stop is reported as such. The frozen TS adapter has neither, so no golden covers
//! them.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use captain_adapters::{
    Adapter, AgentEvent, ClaudeCode, ErrorKind, LaunchKind, RawSignal, RunContext, RunState,
    SpawnSpec,
};
use serde_json::{Value, json};

fn worker_spec() -> SpawnSpec {
    let g: Value = serde_json::from_str(include_str!("golden/claude-code.json")).unwrap();
    serde_json::from_value(g["specs"]["plainWorker"].clone()).unwrap()
}

#[test]
fn a_trial_worker_runs_headless_under_its_cap() {
    let mut spec = worker_spec();
    let pty = ClaudeCode::new().plan(&spec).unwrap();
    assert_eq!(pty.kind, LaunchKind::Pty);
    spec.interactive = Some(false);
    spec.policy.max_budget_usd = Some(1.5);
    let plan = ClaudeCode::new().plan(&spec).unwrap();
    assert_eq!(plan.kind, LaunchKind::Headless);
    assert!(plan.args.iter().any(|a| a == "-p"));
    let at = plan
        .args
        .iter()
        .position(|a| a == "--max-budget-usd")
        .unwrap();
    assert_eq!(plan.args[at + 1], "1.5");
}

#[test]
fn a_budget_stop_is_an_error_of_its_own_kind() {
    let mut spec = worker_spec();
    spec.interactive = Some(false);
    let cc = ClaudeCode::new();
    let plan = cc.plan(&spec).unwrap();
    let ctx = RunContext {
        run_id: "r_0123456789abcdef0123456789abcdef",
        state: RunState::Working,
        plan: &plan,
    };
    let raw = |subtype: &str| RawSignal::Stream {
        data: json!({"type": "result", "subtype": subtype, "is_error": subtype != "success", "total_cost_usd": 1.52}),
    };
    let over = cc.translate(&raw("error_max_budget_usd"), &ctx);
    assert!(over.iter().any(|e| matches!(
        e,
        AgentEvent::Error {
            kind: ErrorKind::Budget,
            retryable: false,
            ..
        }
    )));
    assert!(over.iter().any(
        |e| matches!(e, AgentEvent::Usage { cost_usd: Some(c), .. } if (*c - 1.52).abs() < 1e-9)
    ));
    let ok = cc.translate(&raw("success"), &ctx);
    assert!(!ok.iter().any(|e| matches!(e, AgentEvent::Error { .. })));
}
