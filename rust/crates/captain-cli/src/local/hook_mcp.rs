//! `capi hook PreToolUse --user-mcp`: the person's own MCP tools in a role that never asks
//! (Captain, leaders, verifiers). In dontAsk Claude refuses every call no rule allows (no rule
//! covers every server: `mcp__*` matches none, Claude 2.1.353); in auto its classifier would judge
//! writes with nobody watching. So this hook decides. A tool whose name reads as a lookup runs; anything else is refused with a way out,
//! because a sent mail or a changed file cannot be taken back and nobody watches these roles.
//! A name that reads as both, or as neither, counts as a write.

use serde_json::{Value, json};

/// Verbs of a call that only reads.
const READ: &[&str] = &[
    "get", "list", "search", "read", "fetch", "query", "find", "describe", "view", "lookup",
    "show", "count", "browse", "inspect", "check", "status", "whoami", "info", "preview",
];

/// Words that say a call changes something; they win over a read verb (`get_or_create`).
const WRITE: &[&str] = &[
    "create",
    "update",
    "delete",
    "remove",
    "send",
    "post",
    "write",
    "edit",
    "move",
    "trash",
    "share",
    "set",
    "add",
    "insert",
    "append",
    "upload",
    "reply",
    "forward",
    "comment",
    "archive",
    "rename",
    "copy",
    "duplicate",
    "publish",
    "spawn",
    "stop",
    "cancel",
    "complete",
    "resolve",
    "apply",
    "label",
    "mark",
    "save",
    "patch",
    "put",
    "clear",
    "restore",
    "respond",
    "draft",
    "invite",
    "assign",
    "merge",
    "close",
    "open",
    "start",
    "run",
    "execute",
    "exec",
    "click",
    "type",
    "navigate",
    "press",
    "fill",
    "drag",
    "drop",
    "select",
    "upgrade",
    "convert",
    "link",
];

const REFUSED: &str = "Captain: this role never asks the person, so it only runs the person's \
MCP tools that read. For a change (send, create, edit, delete…), start a worker task for it or ask \
the person to do it.";

/// The decision for `payload`, or `None` to leave the call to Claude's own rules: a tool that is
/// not MCP, or one of the run's own servers (`own`, the connectors' proxy, which gates them).
#[must_use]
pub fn output(payload: &Value, own: &[&str]) -> Option<String> {
    let name = payload.get("tool_name").and_then(Value::as_str)?;
    let rest = name.strip_prefix("mcp__")?;
    let (server, tool) = rest.split_once("__")?;
    if own.contains(&server) {
        return None;
    }
    let (decision, reason) = if reads_only(tool) {
        (
            "allow",
            "Captain: a read-only call to the person's MCP tool.",
        )
    } else {
        ("deny", REFUSED)
    };
    Some(
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": decision,
            "permissionDecisionReason": reason,
        }})
        .to_string(),
    )
}

/// Words of a tool name: `notion-get-self`, `search_threads`, `getUserInfo`.
fn words(tool: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in tool.chars() {
        if !c.is_ascii_alphanumeric() {
            if !cur.is_empty() {
                out.push(std::mem::take(&mut cur));
            }
            prev_lower = false;
            continue;
        }
        if c.is_ascii_uppercase() && prev_lower && !cur.is_empty() {
            out.push(std::mem::take(&mut cur));
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
        cur.push(c.to_ascii_lowercase());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

fn reads_only(tool: &str) -> bool {
    let w = words(tool);
    w.iter().any(|x| READ.contains(&x.as_str())) && !w.iter().any(|x| WRITE.contains(&x.as_str()))
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn decide(name: &str) -> Option<String> {
        let out = output(&json!({ "tool_name": name }), &["jira"])?;
        let v: Value = serde_json::from_str(&out).unwrap();
        Some(
            v["hookSpecificOutput"]["permissionDecision"]
                .as_str()?
                .to_owned(),
        )
    }

    #[test]
    fn reads_run_writes_and_unknowns_are_refused() {
        for read in [
            "mcp__claude_ai_Notion__notion-get-self",
            "mcp__claude_ai_Gmail__search_threads",
            "mcp__claude_ai_Gmail__get_message",
            "mcp__claude_ai_Google_Calendar__list_events",
            "mcp__claude_ai_Google_Drive__read_file_content",
            "mcp__srv__getUserInfo",
        ] {
            assert_eq!(decide(read).as_deref(), Some("allow"), "{read}");
        }
        for write in [
            "mcp__claude_ai_Gmail__send_message",
            "mcp__claude_ai_Gmail__create_draft",
            "mcp__claude_ai_Google_Drive__trash_file",
            "mcp__claude_ai_Notion__notion-update-page",
            "mcp__srv__get_or_create",
            "mcp__plugin_playwright_playwright__browser_click",
            "mcp__claude_ai_Context7__resolve-library-id",
            "mcp__srv__frobnicate",
        ] {
            assert_eq!(decide(write).as_deref(), Some("deny"), "{write}");
        }
        // Not MCP, or the run's own server: Claude's rules and the proxy decide.
        assert_eq!(decide("Bash"), None);
        assert_eq!(decide("mcp__jira__createIssue"), None);
    }
}
