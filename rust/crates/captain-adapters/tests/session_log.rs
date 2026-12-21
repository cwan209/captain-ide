//! Claude Code transcript → `task.report` steps, on synthetic transcripts shaped like 2.1.353's.

use std::collections::BTreeMap;
use std::path::PathBuf;

use captain_adapters::claude_code::session_log::{log_paths, project_dir_name, steps};
use captain_adapters::{Adapter, ClaudeCode, SessionStep, StepKind, StepTokens};

const MAIN: &str = include_str!("fixtures/session_log/main.jsonl");
const ERROR_RESUME: &str = include_str!("fixtures/session_log/error-resume.jsonl");

fn tokens(input: u64, output: u64, cache_read: u64, cache_write: u64) -> StepTokens {
    StepTokens {
        input,
        output,
        cache_read,
        cache_write,
        cache_write_1h: 0,
    }
}

fn brief(s: &SessionStep) -> (StepKind, &str, &str, &str) {
    (s.kind, s.start.as_str(), s.end.as_str(), s.label.as_str())
}

#[test]
fn project_dir_replaces_every_non_alphanumeric() {
    assert_eq!(project_dir_name("/tmp/probe.dir_x"), "-tmp-probe-dir-x");
    assert_eq!(
        project_dir_name("/Users/l/.captain/wt/t_1 a"),
        "-Users-l--captain-wt-t-1-a"
    );
}

#[test]
fn log_path_prefers_claude_config_dir() {
    let mut env = BTreeMap::from([("HOME".to_owned(), "/Users/l".to_owned())]);
    let sid = "5b0e1c2a-0000-4000-8000-000000000001";
    assert_eq!(
        log_paths(&env, "/w/repo", sid),
        vec![PathBuf::from(format!(
            "/Users/l/.claude/projects/-w-repo/{sid}.jsonl"
        ))]
    );
    env.insert("CLAUDE_CONFIG_DIR".into(), "/c".into());
    assert_eq!(
        ClaudeCode::new().session_log_paths(&env, "/w/repo", sid),
        vec![PathBuf::from(format!("/c/projects/-w-repo/{sid}.jsonl"))]
    );
}

#[test]
fn log_path_refuses_odd_session_refs() {
    let env = BTreeMap::from([("HOME".to_owned(), "/h".to_owned())]);
    assert!(log_paths(&env, "/w", "../../etc/passwd").is_empty());
    assert!(log_paths(&env, "/w", "").is_empty());
    assert!(log_paths(&BTreeMap::new(), "/w", "abc").is_empty());
}

#[test]
fn main_transcript() {
    let got = steps(MAIN);
    let shape: Vec<_> = got.iter().map(brief).collect();
    assert_eq!(
        shape,
        vec![
            // Request went out at the attachment, the last line before the reply.
            (
                StepKind::Llm,
                "2026-12-19T08:00:01.050Z",
                "2026-12-19T08:00:04.000Z",
                "→ Bash, Read"
            ),
            (
                StepKind::Tool,
                "2026-12-19T08:00:03.500Z",
                "2026-12-19T08:00:09.000Z",
                "cargo test -p core"
            ),
            (
                StepKind::Tool,
                "2026-12-19T08:00:04.000Z",
                "2026-12-19T08:00:04.200Z",
                "/w/repo/src/lib.rs"
            ),
            // Starts at the later of the two parallel results.
            (
                StepKind::Llm,
                "2026-12-19T08:00:09.000Z",
                "2026-12-19T08:00:12.000Z",
                "reply: The test fails because of X."
            ),
            // Queue and progress lines don't end it; the next prompt does.
            (
                StepKind::Idle,
                "2026-12-19T08:00:12.000Z",
                "2026-12-19T08:01:12.000Z",
                "waiting for input"
            ),
            (
                StepKind::Llm,
                "2026-12-19T08:01:12.000Z",
                "2026-12-19T08:01:14.000Z",
                "→ Task"
            ),
            (
                StepKind::Subagent,
                "2026-12-19T08:01:14.000Z",
                "2026-12-19T08:01:44.000Z",
                "Check the fix"
            ),
            (
                StepKind::Llm,
                "2026-12-19T08:01:44.000Z",
                "2026-12-19T08:01:46.000Z",
                "→ Grep"
            ),
            (
                StepKind::Tool,
                "2026-12-19T08:01:46.000Z",
                "2026-12-19T08:01:46.000Z",
                "fn main"
            ),
        ]
    );
    let at = |i: usize| got.get(i).cloned();
    // Streamed reply: usage repeated on each line, the largest kept, never summed.
    let first = at(0);
    assert_eq!(
        first.as_ref().and_then(|s| s.tokens),
        Some(tokens(10, 80, 1000, 200))
    );
    assert_eq!(
        first.as_ref().and_then(|s| s.model.as_deref()),
        Some("claude-haiku-4-5")
    );
    assert_eq!(first.as_ref().and_then(|s| s.ok), None);

    let bash = at(1);
    assert_eq!(bash.as_ref().and_then(|s| s.ok), Some(false));
    assert_eq!(bash.as_ref().and_then(|s| s.tool.as_deref()), Some("Bash"));
    assert_eq!(
        bash.as_ref().and_then(|s| s.key.as_deref()),
        Some("Bash cargo test -p core --all")
    );
    let read = at(2);
    assert_eq!(read.as_ref().and_then(|s| s.ok), Some(true));
    assert_eq!(
        read.as_ref().and_then(|s| s.key.as_deref()),
        Some("Read /w/repo/src/lib.rs")
    );
    // The sidechain's 999 tokens are not counted; the Task result's usage is.
    let sub = at(6);
    assert_eq!(
        sub.as_ref().and_then(|s| s.tokens),
        Some(tokens(100, 400, 3000, 800))
    );
    assert_eq!(sub.as_ref().and_then(|s| s.key.as_deref()), None);
    assert_eq!(sub.as_ref().and_then(|s| s.ok), Some(true));
    // No result yet: no outcome.
    let grep = at(8);
    assert_eq!(grep.as_ref().and_then(|s| s.ok), None);
    assert_eq!(
        grep.as_ref().and_then(|s| s.key.as_deref()),
        Some("Grep fn main in src")
    );
}

#[test]
fn api_error_and_resumed_session() {
    let got = steps(ERROR_RESUME);
    let shape: Vec<_> = got.iter().map(brief).collect();
    assert_eq!(
        shape,
        vec![
            (
                StepKind::Llm,
                "2026-12-19T09:00:00.000Z",
                "2026-12-19T09:00:00.040Z",
                "API error: API Error: 529 overloaded"
            ),
            // An error reply ends the turn like any other: the gap until the resume is idle.
            (
                StepKind::Idle,
                "2026-12-19T09:00:00.040Z",
                "2026-12-19T10:00:00.000Z",
                "waiting for input"
            ),
            (
                StepKind::Llm,
                "2026-12-19T10:00:00.000Z",
                "2026-12-19T10:00:02.000Z",
                "reply: done"
            ),
        ]
    );
    assert_eq!(got.first().and_then(|s| s.ok), Some(false));
    assert_eq!(got.first().and_then(|s| s.model.clone()), None);
    assert_eq!(
        got.get(2).and_then(|s| s.model.clone()).as_deref(),
        Some("claude-opus-4-5")
    );
    assert_eq!(got.get(2).and_then(|s| s.tokens), Some(tokens(5, 7, 0, 0)));
}

#[test]
fn garbage_never_fails() {
    assert!(steps("").is_empty());
    assert!(steps("{\n[]\nnull\n\"x\"\n{\"type\":\"assistant\"}\n").is_empty());
    let odd = r#"{"type":"assistant","timestamp":"2026-12-19T00:00:00.000Z","message":{"content":"text","usage":5}}"#;
    let got = steps(odd);
    assert_eq!(got.len(), 1);
    assert_eq!(got.first().map(|s| s.label.as_str()), Some("model reply"));
}

/// Written by test/fake-agent with `FAKE_AGENT_CLAUDE_LOG=1`: the black-box suite's transcripts
/// must read back like Claude's.
#[test]
fn fake_agent_transcript() {
    let got = steps(include_str!("fixtures/session_log/fake-agent.jsonl"));
    let kinds: Vec<_> = got
        .iter()
        .map(|s| (s.kind, s.label.as_str(), s.ok))
        .collect();
    assert_eq!(
        kinds,
        vec![
            (StepKind::Llm, "reply: looking", None),
            (StepKind::Llm, "→ Bash", None),
            (StepKind::Tool, "false", Some(false)),
            (StepKind::Llm, "→ Read", None),
            (StepKind::Tool, "/w/a.rs", Some(true)),
            (StepKind::Llm, "reply: Done.", None),
            (StepKind::Idle, "waiting for input", None),
            (StepKind::Llm, "reply: ok", None),
        ]
    );
    assert_eq!(
        got.first().and_then(|s| s.tokens),
        Some(tokens(1000, 50, 19000, 0))
    );
}
