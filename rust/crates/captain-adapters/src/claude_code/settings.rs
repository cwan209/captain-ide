//! The per-run settings file passed with `--settings`. Claude merges hooks across all settings
//! layers, so this adds Captain's hooks without touching the person's own files.

use serde_json::{Map, Value, json};

use super::sandbox::build_sandbox;
use crate::types::SandboxSpec;

/// Hooks Captain listens to (§8.2). Each runs `capi hook <event>` with the payload on stdin.
pub const HOOK_EVENTS: [&str; 10] = [
    "SessionStart",
    "UserPromptSubmit",
    "PostToolUse",
    // A failed tool call fires this instead of PostToolUse (Claude Code 2.1.347).
    "PostToolUseFailure",
    "PermissionRequest",
    "Notification",
    "Stop",
    "StopFailure",
    "Interrupt",
    "SessionEnd",
];

const TOOL_EVENTS: [&str; 3] = ["PostToolUse", "PostToolUseFailure", "PermissionRequest"];

/// `capi hook` gives up after 1 s and spools; the agent-side timeout is only a backstop.
const HOOK_TIMEOUT_S: u64 = 5;

/// `PermissionRequest` holds the hook open while the person decides in Captain: only while it is
/// open can Needs you answer (a 5 min wait failed on the Mac mini, 12/17). The daemon gives up a
/// minute before this.
pub const PERMISSION_HOOK_TIMEOUT_S: u64 = 24 * 60 * 60;

/// POSIX single-quote: hook commands run through a shell, and `capi` may live under a path with
/// spaces.
#[must_use]
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

#[must_use]
pub fn build_settings(
    cap_path: &str,
    sandbox: Option<&SandboxSpec>,
    claude_ai_connectors: bool,
    mcp_gate: Option<&[String]>,
    writes_only_in: Option<&str>,
) -> Value {
    let cap = shell_quote(cap_path);
    let mut hooks = Map::new();
    for event in HOOK_EVENTS {
        let timeout = if event == "PermissionRequest" {
            PERMISSION_HOOK_TIMEOUT_S
        } else {
            HOOK_TIMEOUT_S
        };
        let mut entry = Map::new();
        if TOOL_EVENTS.contains(&event) {
            entry.insert("matcher".into(), json!("*"));
        }
        entry.insert(
            "hooks".into(),
            json!([{ "type": "command", "command": format!("{cap} hook {event}"), "timeout": timeout }]),
        );
        hooks.insert(event.into(), json!([entry]));
    }
    // Bash runs without asking inside the sandbox, and that rule (or auto mode's classifier) would
    // approve a retry outside it, or one that opens extra hosts, too. Luke 12/16: such a retry asks
    // him, through this hook. A run that may not leave its sandbox gets extra hosts refused.
    let mut pre = Vec::new();
    if let Some(s) = sandbox {
        let locked = if s.allow_escape == Some(false) {
            " --sandbox-locked"
        } else {
            ""
        };
        pre.push(json!({
            "matcher": "Bash",
            "hooks": [{
                "type": "command",
                "command": format!("{cap} hook PreToolUse{locked}"),
                "timeout": PERMISSION_HOOK_TIMEOUT_S,
            }],
        }));
    }
    // `capi hook PreToolUse --user-mcp <own servers>`: lookups through the person's MCP tools run,
    // writes are refused; the run's own servers are left to Claude's rules and the daemon's proxy.
    if let Some(own) = mcp_gate {
        pre.push(json!({
            "matcher": "^mcp__",
            "hooks": [{
                "type": "command",
                "command": format!(
                    "{cap} hook PreToolUse --user-mcp {}",
                    shell_quote(&own.join(","))
                ),
                "timeout": HOOK_TIMEOUT_S,
            }],
        }));
    }
    // Auto mode approves every file edit in the working directory without its classifier. A role
    // that may write only in one place (Captain: its drafts) keeps that limit through this hook.
    if let Some(dir) = writes_only_in {
        pre.push(json!({
            "matcher": "Write|Edit|MultiEdit|NotebookEdit",
            "hooks": [{
                "type": "command",
                "command": format!("{cap} hook PreToolUse --writes-only {}", shell_quote(dir)),
                "timeout": HOOK_TIMEOUT_S,
            }],
        }));
        // The same role's Bash runs `capi` with text in it: backticks and `$(` there are run by
        // the shell, whatever an allow rule approved (#752).
        pre.push(json!({
            "matcher": "Bash",
            "hooks": [{
                "type": "command",
                "command": format!("{cap} hook PreToolUse --plain-bash"),
                "timeout": HOOK_TIMEOUT_S,
            }],
        }));
    }
    if !pre.is_empty() {
        hooks.insert("PreToolUse".into(), Value::Array(pre));
    }
    let mut out = Map::new();
    out.insert("hooks".into(), Value::Object(hooks));
    // Only one statusLine exists; `capi hook statusline` runs the person's own one too.
    out.insert(
        "statusLine".into(),
        json!({ "type": "command", "command": format!("{cap} hook statusline") }),
    );
    // Default is `hold` (ask a person): without this, Captain's messages wait forever.
    out.insert("crossSessionInbound".into(), json!("accept"));
    // After a few auto-mode blocks Claude offers /auto-mode-setup in a dialog at the end of a
    // turn: in an agent's pane nobody answers it, and its draft would write ~/.claude.
    out.insert("skillOverrides".into(), json!({ "auto-mode-setup": "off" }));
    // Off unless the daemon says so: 158 connector tool definitions once cost ~160k tokens a start
    // (Mac mini 12/16). The daemon turns them on for every role by default (Luke 12/21).
    if !claude_ai_connectors {
        out.insert("disableClaudeAiConnectors".into(), json!(true));
    }
    if let Some(s) = sandbox {
        out.extend(build_sandbox(s));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn mcp_gate_hook_names_the_runs_own_servers() {
        let own = ["jira".to_owned(), "slack".to_owned()];
        let s = build_settings("/bin/capi", None, false, Some(&own), None);
        let pre = s["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 1);
        assert_eq!(pre[0]["matcher"], "^mcp__");
        assert_eq!(
            pre[0]["hooks"][0]["command"],
            "'/bin/capi' hook PreToolUse --user-mcp 'jira,slack'"
        );

        let s = build_settings("/bin/capi", None, false, None, None);
        assert!(s["hooks"].get("PreToolUse").is_none());
    }

    #[test]
    fn writes_only_hook_covers_every_file_writing_tool() {
        let s = build_settings("/bin/capi", None, false, None, Some("/h/drafts"));
        let pre = s["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 2);
        assert_eq!(pre[0]["matcher"], "Write|Edit|MultiEdit|NotebookEdit");
        assert_eq!(
            pre[0]["hooks"][0]["command"],
            "'/bin/capi' hook PreToolUse --writes-only '/h/drafts'"
        );
        assert_eq!(pre[1]["matcher"], "Bash");
        assert_eq!(
            pre[1]["hooks"][0]["command"],
            "'/bin/capi' hook PreToolUse --plain-bash"
        );
    }
}
