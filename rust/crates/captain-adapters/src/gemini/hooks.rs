//! Quoll's hooks in a Gemini run. agy reads them from `.agents/hooks.json` of each folder of its
//! workspace, so the run gets a folder of its own beside the worktree: nothing is written to the
//! person's `~/.gemini` or to their repository.

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::claude_code::settings::{PERMISSION_HOOK_TIMEOUT_S, shell_quote};

/// `capi hook` gives up after 1 s and spools; this is only a backstop.
const HOOK_TIMEOUT_S: u64 = 5;

/// What `capi hook` needs to decide about a call without asking the daemon. A file only Quoll
/// writes: the agent's own folders would let it change its rules.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rules {
    /// Commands that are always refused, as Claude's permission rules.
    pub deny: Vec<String>,
    /// Folders where files may be written without a question.
    pub writes: Vec<String>,
    /// Folders in those that stay closed.
    pub closed: Vec<String>,
    /// Whether what goes beyond the sandbox is asked of the person; refused otherwise.
    pub asks: bool,
}

/// `.agents/hooks.json`. The hook before a tool call waits for the person when it must.
#[must_use]
pub fn config(cap_path: &str, rules_file: &str) -> Value {
    let cap = shell_quote(cap_path);
    let run = |event: &str, more: &str, timeout: u64| {
        json!({
            "type": "command",
            "command": format!("{cap} hook --gemini {event}{more}"),
            "timeout": timeout,
        })
    };
    let tell = |event: &str| json!([run(event, "", HOOK_TIMEOUT_S)]);
    let rules = format!(" {}", shell_quote(rules_file));
    let before = run("PreToolUse", &rules, PERMISSION_HOOK_TIMEOUT_S);
    let after = run("PostToolUse", "", HOOK_TIMEOUT_S);
    json!({ "quoll": {
        "SessionStart": tell("SessionStart"),
        "PreInvocation": tell("PreInvocation"),
        "PostInvocation": tell("PostInvocation"),
        "Stop": tell("Stop"),
        "PreToolUse": [{ "matcher": "*", "hooks": [before] }],
        "PostToolUse": [{ "matcher": "*", "hooks": [after] }],
    }})
}
