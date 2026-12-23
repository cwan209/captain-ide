//! Auto mode without its safety check. The check runs on Anthropic's server, and a gateway between
//! Claude Code and the server may not pass it on. Claude then refuses every call no rule allows and
//! tells only the agent; one of the two ways fires no hook at all (2.1.357).

use serde_json::Value;

/// How Claude's refusal starts. The first: the check cannot run. The second: Claude first wants the
/// person to read a notice about the check, which an agent's settings (`denyInsteadOfPrompting`)
/// turn into a refusal. What a rule or hook asks about goes to the permission hook instead.
const REFUSALS: [&str; 2] = [
    "Auto mode is unavailable: its safety check does not run for this session",
    "Permission for this tool use was denied. It requires approval, and this session has no approval surface",
];

/// Whether Claude refused a call in this session log for want of the check, after `since` (ISO).
#[must_use]
pub fn unchecked(log: &str, since: &str) -> bool {
    log.lines()
        .filter(|l| REFUSALS.iter().any(|r| l.contains(r)))
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter(|rec| {
            let at = rec.get("timestamp").and_then(Value::as_str);
            at.is_some_and(|at| at >= since)
        })
        .any(|rec| {
            let parts = rec.pointer("/message/content").and_then(Value::as_array);
            parts.into_iter().flatten().any(refused)
        })
}

/// Only an error Claude itself gave: a file or a command's output may hold the same words.
fn refused(part: &Value) -> bool {
    part.get("type").and_then(Value::as_str) == Some("tool_result")
        && part.get("is_error").and_then(Value::as_bool) == Some(true)
        && part
            .get("content")
            .and_then(Value::as_str)
            .is_some_and(|c| REFUSALS.iter().any(|r| c.starts_with(r)))
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn line(content: &str, is_error: bool) -> String {
        let part = json!({"type": "tool_result", "tool_use_id": "t", "content": content, "is_error": is_error});
        json!({"type": "user", "timestamp": "2026-12-23T20:31:58.194Z", "message": {"role": "user", "content": [part]}}).to_string()
    }

    // Both recorded from Claude Code 2.1.357 behind a gateway that drops the check.
    const NO_CHECK: &str = "Auto mode is unavailable: its safety check does not run for this session, so Bash was not run. Other actions that need the check will be denied too";
    const NOTICE: &str = "Permission for this tool use was denied. It requires approval, and this session has no approval surface: the setting permissions.denyInsteadOfPrompting is on";

    #[test]
    fn both_refusals_are_seen_among_other_lines() {
        for text in [NO_CHECK, NOTICE] {
            let log = format!("cut off\"}}\n{}\n{}\n", line("ok", false), line(text, true));
            assert!(unchecked(&log, "2026-12-23T20:31:50.000Z"), "{text}");
            assert!(!unchecked(&log, "2026-12-23T20:32:00.000Z"), "{text}");
        }
    }

    #[test]
    fn the_same_words_elsewhere_are_no_refusal() {
        let read = line(NO_CHECK, false);
        let grep = line(&format!("Exit code 1\n{NO_CHECK}"), true);
        let said = json!({"type": "assistant", "timestamp": "2026-12-23T20:31:58.194Z", "message": {"content": [{"type": "text", "text": NO_CHECK}]}});
        assert!(!unchecked(&format!("{read}\n{grep}\n{said}\n"), ""));
        assert!(!unchecked(&line("Blocked by classifier", true), ""));
    }
}
