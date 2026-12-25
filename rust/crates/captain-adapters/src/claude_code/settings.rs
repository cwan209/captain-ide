//! The per-run settings file passed with `--settings`. Claude merges hooks across all settings
//! layers, so this adds Captain's hooks without touching the person's own files.

use serde_json::{Map, Value, json};

use super::sandbox::build_sandbox;
use crate::types::{Confine, SandboxSpec};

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

/// More than `capi hook` waits for the daemon's word on a command that writes on GitHub.
const POST_TIMEOUT_S: u64 = 60;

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

/// What `capi hook PreToolUse` decides about calls to the web and MCP servers.
#[derive(Debug, Clone, Copy, Default)]
pub struct McpHook<'a> {
    /// Refuse what does more than read, except through these servers, the run's own.
    pub gate: Option<&'a [String]>,
    /// Allow what only reads.
    pub reads: bool,
}

/// What `capi hook PreToolUse` decides about the tools that write files. They do not run in the
/// sandbox, and auto mode approves them without asking.
#[derive(Debug, Clone, Copy, Default)]
pub enum Writes<'a> {
    #[default]
    Unchecked,
    /// Only below this directory (Captain: its drafts).
    OnlyIn(&'a str),
    /// Not below Captain's folder, but for the run's own directory; `ask` only with the person's yes.
    KeepOut {
        captain_home: &'a str,
        own: &'a str,
        ask: &'a [String],
    },
}

impl Writes<'_> {
    /// The flags of the hook that decides, if any does.
    fn flags(self) -> Option<String> {
        match self {
            Writes::Unchecked => None,
            Writes::OnlyIn(dir) => Some(format!("--writes-only {}", shell_quote(dir))),
            Writes::KeepOut {
                captain_home,
                own,
                ask,
            } => {
                let paths: Vec<String> = [captain_home, own]
                    .into_iter()
                    .chain(ask.iter().map(String::as_str))
                    .map(shell_quote)
                    .collect();
                Some(format!("--keep-out {}", paths.join(" ")))
            }
        }
    }
}

/// `SessionStart` is told where `capi` is, for a person whose own settings give Claude another PATH.
fn hook_args(event: &str, cap_path: &str) -> String {
    match cap_path.rsplit_once('/') {
        Some((dir, _)) if event == "SessionStart" && !dir.is_empty() => {
            format!(" --path {}", shell_quote(dir))
        }
        _ => String::new(),
    }
}

fn before_bash(cap: &str, args: &str, timeout: u64) -> Value {
    json!({
        "matcher": "Bash",
        "hooks": [{
            "type": "command",
            "command": format!("{cap} hook PreToolUse{args}"),
            "timeout": timeout,
        }],
    })
}

#[must_use]
pub fn build_settings(
    cap_path: &str,
    sandbox: Option<&SandboxSpec>,
    claude_ai_connectors: bool,
    mcp: McpHook<'_>,
    writes: Writes<'_>,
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
        let args = hook_args(event, cap_path);
        entry.insert(
            "hooks".into(),
            json!([{ "type": "command", "command": format!("{cap} hook {event}{args}"), "timeout": timeout }]),
        );
        hooks.insert(event.into(), json!([entry]));
    }
    // Bash runs without asking inside the sandbox, and that rule (or auto mode's classifier) would
    // approve a retry outside it, or one that opens extra hosts, too. Luke 12/16: such a retry asks
    // him, through this hook. A run that may not leave its sandbox gets extra hosts refused.
    let mut pre = Vec::new();
    // Unless every host is open to it anyway: then there is nothing left to refuse.
    let locked = sandbox.is_some_and(|s| s.allow_escape == Some(false));
    let watched = sandbox.is_some_and(|s| match s.confine {
        None => true,
        Some(Confine::Personal) => !locked,
        Some(Confine::ReadOnly | Confine::Nothing) => false,
    });
    if watched {
        let locked = if locked { " --sandbox-locked" } else { "" };
        pre.push(before_bash(&cap, locked, PERMISSION_HOOK_TIMEOUT_S));
    }
    // Lookups run; a gated role has the rest refused, except through the run's own servers, which
    // are left to Claude's rules and the daemon's proxy.
    let flags = match mcp.gate {
        Some(own) => Some(format!("--user-mcp {}", shell_quote(&own.join(",")))),
        None => mcp.reads.then(|| "--mcp-reads".to_owned()),
    };
    if let Some(flags) = flags {
        // Not allow rules for the web tools: Claude merges those into the sandbox's hosts.
        let matcher = if mcp.reads {
            "^(mcp__.*|WebFetch|WebSearch)$"
        } else {
            "^mcp__"
        };
        pre.push(json!({
            "matcher": matcher,
            "hooks": [{
                "type": "command",
                "command": format!("{cap} hook PreToolUse {flags}"),
                "timeout": HOOK_TIMEOUT_S,
            }],
        }));
    }
    if let Some(flags) = writes.flags() {
        pre.push(json!({
            "matcher": "Write|Edit|MultiEdit|NotebookEdit",
            "hooks": [{
                "type": "command",
                "command": format!("{cap} hook PreToolUse {flags}"),
                "timeout": HOOK_TIMEOUT_S,
            }],
        }));
    }
    if matches!(writes, Writes::OnlyIn(_)) {
        // The same role's Bash runs `capi` with text in it: backticks and `$(` there are run by
        // the shell, whatever an allow rule approved (#752).
        pre.push(before_bash(&cap, " --plain-bash", HOOK_TIMEOUT_S));
    }
    if !watched && !matches!(writes, Writes::OnlyIn(_)) {
        // The hook above also says that a command starts. The daemon counts tests as run on some
        // files only when it saw them start (`verify/service/proven.rs`).
        // It also waits for the daemon's word on what an agent writes on GitHub.
        pre.push(before_bash(&cap, " --starts", POST_TIMEOUT_S));
    }
    if !pre.is_empty() {
        hooks.insert("PreToolUse".into(), Value::Array(pre));
    }
    let mut out = Map::new();
    out.insert("hooks".into(), Value::Object(hooks));
    // A person who switched hooks off in their own settings switched these off too: no card for a
    // permission, no cost, and nothing kept agents out of what is closed to them (exploratory I89,
    // 12/23). Claude has no switch for only theirs, so in an agent their hooks run again.
    out.insert("disableAllHooks".into(), json!(false));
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
    // After each turn Claude asks its model what the person might type next, with the whole
    // conversation: about 18% of what Quoll's chat cost in a day with real Claude (12/24). Nobody
    // sees that in the app's message box.
    out.insert("promptSuggestionEnabled".into(), json!(false));
    // Off unless the daemon says so: 158 connector tool definitions once cost ~160k tokens a start
    // (Mac mini 12/16). The daemon turns them on for every role by default (Luke 12/21).
    if !claude_ai_connectors {
        out.insert("disableClaudeAiConnectors".into(), json!(true));
    }
    if let Some(s) = sandbox {
        let own = match writes {
            Writes::OnlyIn(dir) => dir,
            Writes::KeepOut { own, .. } => own,
            Writes::Unchecked => "",
        };
        out.extend(build_sandbox(s, own));
    }
    Value::Object(out)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]
    use super::*;

    #[test]
    fn the_persons_settings_neither_switch_hooks_off_nor_hide_capi() {
        let none = McpHook::default();
        let s = build_settings("/o'b/capi", None, false, none, Writes::Unchecked);
        assert_eq!(s["disableAllHooks"], false);
        assert_eq!(s["promptSuggestionEnabled"], false);
        assert_eq!(
            s["hooks"]["SessionStart"][0]["hooks"][0]["command"],
            r"'/o'\''b/capi' hook SessionStart --path '/o'\''b'"
        );
    }

    #[test]
    fn mcp_gate_hook_names_the_runs_own_servers() {
        let own = ["jira".to_owned(), "slack".to_owned()];
        let hook = |gate, reads| {
            let mcp = McpHook { gate, reads };
            let s = build_settings("/bin/capi", None, false, mcp, Writes::Unchecked);
            let pre = &s["hooks"]["PreToolUse"];
            [&pre[0]["matcher"], &pre[0]["hooks"][0]["command"]]
                .map(|v| v.as_str().unwrap_or_default().to_owned())
        };
        let gated = "'/bin/capi' hook PreToolUse --user-mcp 'jira,slack'";
        let reads = "'/bin/capi' hook PreToolUse --mcp-reads";
        let web = "^(mcp__.*|WebFetch|WebSearch)$";
        assert_eq!(hook(Some(&own[..]), false), ["^mcp__", gated]);
        assert_eq!(hook(Some(&own[..]), true), [web, gated]);
        assert_eq!(hook(None, true), [web, reads]);
        let starts = "'/bin/capi' hook PreToolUse --starts";
        assert_eq!(hook(None, false), ["Bash", starts]);
    }

    #[test]
    fn writes_only_hook_covers_every_file_writing_tool() {
        let s = build_settings(
            "/bin/capi",
            None,
            false,
            McpHook::default(),
            Writes::OnlyIn("/h/drafts"),
        );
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
        let (captain_home, own) = ("/h", "/h/worktrees/t");
        let keep = Writes::KeepOut {
            captain_home,
            own,
            ask: &[],
        };
        let s = build_settings("/bin/capi", None, false, McpHook::default(), keep);
        let pre = s["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(pre.len(), 2);
        assert_eq!(
            pre[0]["hooks"][0]["command"],
            "'/bin/capi' hook PreToolUse --keep-out '/h' '/h/worktrees/t'"
        );
    }
}
