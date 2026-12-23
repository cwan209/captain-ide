//! `agents.workerLimits: auto` (Rust only, so no golden covers it): a worker runs without a sandbox
//! and Captain's own secrets still stay closed to its file tools.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use captain_adapters::{Adapter, ClaudeCode, LaunchPlan, SpawnSpec};
use serde_json::{Value, json};

fn worker_spec() -> SpawnSpec {
    let g: Value = serde_json::from_str(include_str!("golden/claude-code.json")).unwrap();
    let all = g["specs"].as_object().unwrap();
    let sandboxed = all
        .values()
        .find(|s| s["role"] == "worker" && s["sandbox"].is_object())
        .expect("a sandboxed worker");
    serde_json::from_value(sandboxed.clone()).unwrap()
}

fn settings(plan: &LaunchPlan) -> Value {
    let file = plan
        .setup_files
        .iter()
        .find(|f| f.path.ends_with("claude-settings.json"))
        .unwrap();
    serde_json::from_str(&file.content).unwrap()
}

fn bash_hooks(settings: &Value) -> usize {
    settings["hooks"]["PreToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|h| h["matcher"] == "Bash")
        .count()
}

#[test]
fn a_free_worker_has_no_sandbox_and_no_way_to_captains_secrets() {
    let mut spec = worker_spec();
    if let Some(s) = spec.sandbox.as_mut() {
        s.ssh_agent_socket = Some("/tmp/agent.sock".into());
    }
    let limited = settings(&ClaudeCode::new().plan(&spec).unwrap());
    assert_eq!(limited["sandbox"]["enabled"], true);
    assert_eq!(bash_hooks(&limited), 1);

    spec.policy.no_sandbox = Some(true);
    let plan = ClaudeCode::new().plan(&spec).unwrap();
    let free = settings(&plan);
    assert_eq!(free["sandbox"], json!({ "enabled": false }));
    // The hook that turns a request to leave the sandbox into a card has nothing left to do.
    assert_eq!(bash_hooks(&free), 0);
    assert_eq!(free["permissions"]["deny"], limited["permissions"]["deny"]);
    // The person may take longer than the two minutes Claude's own dialog waits.
    assert_eq!(free["permissions"]["denyInsteadOfPrompting"], true);
    assert!(
        limited["permissions"]
            .get("denyInsteadOfPrompting")
            .is_none()
    );
    let home = &spec.sandbox.as_ref().unwrap().captain_home;
    let home = home.trim_end_matches('/');
    let deny = free["permissions"]["deny"].as_array().unwrap();
    assert!(deny.contains(&json!(format!("Read(/{home}/user.key)"))));
    let keep_out = free["hooks"]["PreToolUse"]
        .as_array()
        .unwrap()
        .iter()
        .any(|h| {
            h["hooks"][0]["command"]
                .as_str()
                .unwrap()
                .contains("--keep-out")
        });
    assert!(keep_out);
    // A question Claude asks itself still reaches the person.
    assert!(free["hooks"]["PermissionRequest"].is_array());
    assert_eq!(
        plan.env.get("SSH_AUTH_SOCK").map(String::as_str),
        Some("/tmp/agent.sock")
    );
}
