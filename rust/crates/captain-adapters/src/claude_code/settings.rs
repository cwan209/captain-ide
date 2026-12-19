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
    if let Some(s) = sandbox {
        let locked = if s.allow_escape == Some(false) {
            " --sandbox-locked"
        } else {
            ""
        };
        hooks.insert(
            "PreToolUse".into(),
            json!([{
                "matcher": "Bash",
                "hooks": [{
                    "type": "command",
                    "command": format!("{cap} hook PreToolUse{locked}"),
                    "timeout": PERMISSION_HOOK_TIMEOUT_S,
                }],
            }]),
        );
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
    // The person's claude.ai connectors are not for agents (158 tool definitions, ~160k tokens on
    // the Mac mini, 12/16). Captain keeps them: it talks to the person.
    if !claude_ai_connectors {
        out.insert("disableClaudeAiConnectors".into(), json!(true));
    }
    if let Some(s) = sandbox {
        out.extend(build_sandbox(s));
    }
    Value::Object(out)
}
