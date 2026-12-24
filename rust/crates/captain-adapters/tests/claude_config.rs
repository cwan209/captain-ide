//! A test install moves Claude's config with `CLAUDE_CONFIG_DIR` and signs in with
//! `CLAUDE_CODE_OAUTH_TOKEN`: agents must get both.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use captain_adapters::{Adapter, ClaudeCode, SpawnSpec};
use serde_json::Value;

fn worker_spec() -> SpawnSpec {
    let g: Value = serde_json::from_str(include_str!("golden/claude-code.json")).unwrap();
    serde_json::from_value(g["specs"]["plainWorker"].clone()).unwrap()
}

#[test]
fn agents_get_the_moved_config_and_its_sign_in() {
    let mut spec = worker_spec();
    spec.host_env
        .insert("CLAUDE_CONFIG_DIR".into(), "/tmp/run/claude".into());
    spec.host_env
        .insert("CLAUDE_CODE_OAUTH_TOKEN".into(), "tok".into());
    spec.host_env
        .insert("CLAUDE_CODE_ENTRYPOINT".into(), "x".into());
    let plan = ClaudeCode::new().plan(&spec).unwrap();
    assert_eq!(
        plan.env.get("CLAUDE_CONFIG_DIR").map(String::as_str),
        Some("/tmp/run/claude")
    );
    assert_eq!(
        plan.env.get("CLAUDE_CODE_OAUTH_TOKEN").map(String::as_str),
        Some("tok")
    );
    // Other Claude variables of the daemon's own environment still stay out.
    assert!(!plan.env.contains_key("CLAUDE_CODE_ENTRYPOINT"));
}

#[test]
fn no_agent_runs_the_persons_scheduled_tasks() {
    let g: Value = serde_json::from_str(include_str!("golden/claude-code.json")).unwrap();
    for (name, spec) in g["specs"].as_object().unwrap() {
        let mut spec: SpawnSpec = serde_json::from_value(spec.clone()).unwrap();
        spec.host_env
            .insert("CLAUDE_CODE_DISABLE_CRON".into(), "0".into());
        let env = ClaudeCode::new().plan(&spec).unwrap().env;
        assert_eq!(env["CLAUDE_CODE_DISABLE_CRON"], "1", "{name}");
    }
}

#[test]
fn agents_go_through_the_proxy_the_daemon_was_given() {
    let mut spec = worker_spec();
    for (k, v) in [
        ("HTTPS_PROXY", "http://proxy.example:8080"),
        ("NODE_EXTRA_CA_CERTS", "/corp.pem"),
    ] {
        spec.host_env.insert(k.into(), v.into());
    }
    let env = ClaudeCode::new().plan(&spec).unwrap().env;
    assert_eq!(env["HTTPS_PROXY"], "http://proxy.example:8080");
    assert_eq!(env["NODE_EXTRA_CA_CERTS"], "/corp.pem");
    // Connectors answer on this machine.
    assert_eq!(env["NO_PROXY"], "127.0.0.1,localhost");
}
