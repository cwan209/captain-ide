//! A verdict stands alone on its line. The allow rule for it (`runs/policy.rs`) covers one command;
//! with `; echo "exit $?"` behind it, as a check is told to end its tests, Claude's auto mode judged
//! the line and refused it twice, and a new verifier did all the work again (real Claude, 12/27). So
//! the rest of the line is refused here, at once and with the reason.

use serde_json::{Value, json};

use super::hook_bash::parts;

const ALONE: &str = "Not run, and nothing was recorded: the verdict has to stand alone. Run the same `capi verdict record …` again with nothing before or after it, no `; echo`, no `cd`. It says by itself whether it was recorded.";

fn is_verdict(part: &str) -> bool {
    let mut words = part.split_whitespace();
    matches!(words.next(), Some("capi" | "quoll"))
        && words.next() == Some("verdict")
        && words.next() == Some("record")
}

/// These have a rule of their own.
fn has_a_rule(part: &str) -> bool {
    ["head -", "tail -", "capi ", "quoll "]
        .iter()
        .any(|p| part.trim_start().starts_with(p))
}

/// The refusal of `payload`, or `None` to leave the call to Claude's own rules.
#[must_use]
pub fn output(payload: &Value) -> Option<String> {
    if payload.get("tool_name").and_then(Value::as_str) != Some("Bash") {
        return None;
    }
    let command = payload.pointer("/tool_input/command")?.as_str()?;
    // The lines of a here-document are text, not commands.
    if command.contains("<<") {
        return None;
    }
    let parts = parts(command);
    let parts: Vec<&String> = parts.iter().filter(|p| !p.trim().is_empty()).collect();
    let beside = |p: &&&String| !has_a_rule(p);
    if !parts.iter().any(|p| is_verdict(p)) || !parts.iter().any(|p| beside(&p)) {
        return None;
    }
    Some(
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": ALONE,
        }})
        .to_string(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn refused(command: &str) -> bool {
        output(&json!({"tool_name": "Bash", "tool_input": {"command": command}})).is_some()
    }

    #[test]
    fn a_verdict_has_nothing_beside_it() {
        let verdict = "capi verdict record --result pass --passed 8 --total 8 --summary '没有不成立的标准；a; b && c\n- [pass] `x` | \"$TMPDIR\"\nDetails: it’s'";
        for fine in ["", "\n", " 2>&1", " | tail -5", " 2>&1 | head -20"] {
            assert!(!refused(&format!("{verdict}{fine}")), "{fine}");
        }
        for tail in [
            " ; echo \"exit $?\"",
            "; echo $?",
            " && echo ok",
            "\necho $?",
        ] {
            assert!(refused(&format!("{verdict}{tail}")), "{tail}");
        }
        assert!(refused(&format!("cd x && {verdict}")));
        assert!(!refused(&format!("{verdict} && capi task get t_1")));
        assert!(!refused(
            "capi verdict record --summary \"$(cat <<'E'\nall\nE\n)\""
        ));
    }

    #[test]
    fn other_commands_are_left_alone() {
        for command in [
            "npm test; echo \"exit $?\"",
            "capi task get t_1; echo $?",
            "echo 'capi verdict record --result pass'; ls",
        ] {
            assert!(!refused(command), "{command}");
        }
    }
}
