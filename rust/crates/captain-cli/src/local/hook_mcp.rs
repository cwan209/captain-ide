//! `capi hook PreToolUse` for the calls that reach the web or an MCP server. What only reads
//! (`captain_protocol::reads`) is allowed here, in every role, before Claude's rules or auto mode's
//! classifier see it (Luke 12/22: "All the read access should be allowed").
//!
//! The rest depends on the role. `--mcp-reads` (workers) leaves it to Claude: the classifier, or a
//! card. `--user-mcp` is for roles that never ask (Captain, leaders, verifiers): a sent mail or a
//! changed file cannot be taken back and nobody watches them, so it is refused with a way out.

use captain_protocol::reads;
use serde_json::{Value, json};

const REFUSED: &str = "Captain: this role never asks the person, so it only runs the person's \
MCP tools that read. For a change (send, create, edit, delete…), start a worker task for it or ask \
the person to do it.";

/// Who decides when a call does more than read.
#[derive(Debug, Clone, Copy)]
pub enum Rest<'a> {
    /// Claude's own rules.
    Claude,
    /// Nobody: refused, except for the run's own servers (the connectors' proxy, which gates them).
    Refused { own: &'a [&'a str] },
}

/// The decision for `payload`, or `None` to leave the call to Claude's own rules.
#[must_use]
pub fn output(payload: &Value, rest: Rest<'_>) -> Option<String> {
    let name = payload.get("tool_name").and_then(Value::as_str)?;
    let (decision, reason) = if reads::only_reads(name, payload.get("tool_input")) {
        ("allow", "Captain: this call only reads.")
    } else {
        let Rest::Refused { own } = rest else {
            return None;
        };
        let (server, _) = name.strip_prefix("mcp__")?.split_once("__")?;
        if own.contains(&server) {
            return None;
        }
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

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]
    use super::*;

    fn decide(name: &str, input: &Value, rest: Rest<'_>) -> Option<String> {
        let out = output(&json!({ "tool_name": name, "tool_input": input }), rest)?;
        let v: Value = serde_json::from_str(&out).unwrap();
        Some(
            v["hookSpecificOutput"]["permissionDecision"]
                .as_str()?
                .to_owned(),
        )
    }

    const REFUSE: Rest<'_> = Rest::Refused { own: &["jira"] };

    #[test]
    fn reads_run_in_every_role() {
        for rest in [REFUSE, Rest::Claude] {
            for (name, input) in [
                ("mcp__claude_ai_Notion__notion-get-self", json!({})),
                (
                    "mcp__claude_ai_Gmail__search_threads",
                    json!({"query": "x"}),
                ),
                ("mcp__jira__getJiraIssue", json!({"key": "A-1"})),
                ("mcp__db__run_query", json!({"sql": "select 1"})),
                ("WebFetch", json!({"url": "https://example.com"})),
                ("WebSearch", json!({"query": "x"})),
            ] {
                assert_eq!(
                    decide(name, &input, rest).as_deref(),
                    Some("allow"),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn the_rest_is_refused_or_left_to_claude() {
        for (name, input) in [
            ("mcp__claude_ai_Gmail__send_message", json!({})),
            ("mcp__claude_ai_Google_Drive__trash_file", json!({})),
            ("mcp__srv__get_or_create", json!({})),
            ("mcp__db__run_query", json!({"sql": "delete from t"})),
            ("mcp__srv__get_secret", json!({})),
            ("mcp__srv__frobnicate", json!({})),
        ] {
            assert_eq!(
                decide(name, &input, REFUSE).as_deref(),
                Some("deny"),
                "{name}"
            );
            assert_eq!(decide(name, &input, Rest::Claude), None, "{name}");
        }
        // Not MCP, or the run's own server: Claude's rules and the proxy decide.
        for name in ["Bash", "WebFetch", "mcp__jira__createIssue"] {
            assert_eq!(decide(name, &json!({}), REFUSE), None, "{name}");
        }
    }
}
