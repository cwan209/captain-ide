use serde_json::json;

use super::Report;
use super::tests::run;
use crate::testkit::{runtime_with, store};

#[tokio::test]
async fn an_ended_runs_commands_outlive_the_agents_own_log() {
    let dir = tempfile::tempdir().unwrap();
    let claude = dir.path().join("claude");
    let rt = runtime_with(
        &dir.path().join("home"),
        &[("CLAUDE_CONFIG_DIR", claude.to_str().unwrap())],
    );
    let mut r = run("r_1", "t_1", 0, 0, Some(9), 0.0);
    r.cwd = "/work/tree".into();
    r.session_ref = Some("s-1".into());
    let logs = claude.join("projects/-work-tree");
    std::fs::create_dir_all(&logs).unwrap();
    let long = format!(
        "cat > look.sh <<'EOF'\n{}\nEOF",
        "npm run seed\n".repeat(50)
    );
    let line = json!({"type": "assistant", "timestamp": "2026-12-25T01:00:00.000Z", "message": {"content": [
        {"type": "tool_use", "id": "a", "name": "Bash", "input": {"command": long}}]}});
    std::fs::write(logs.join("s-1.jsonl"), line.to_string()).unwrap();
    std::fs::create_dir_all(rt.config.runs_dir.join("r_1")).unwrap();

    let report = Report::new(rt.clone(), store(&rt));
    assert_eq!(report.commands_of(&r).unwrap()[0].command, long);
    std::fs::remove_dir_all(&claude).unwrap();
    assert_eq!(report.commands_of(&r).unwrap()[0].command, long);
}
