//! `capi hook PreToolUse --plain-bash`: Captain's Bash may not run command substitution. Its
//! `capi` allow rule approved a `capi task new` whose double-quoted acceptance held a command in
//! backticks, and the shell ran that command in Captain's workspace (#752, Mac mini 12/21):
//! backticks and `$(` inside double quotes are code, not text.

use serde_json::{Value, json};

/// `capi task set` has no file options, so single quotes come first (Mac mini 12/21: Captain tried
/// `--acceptance-file` on a set and got "unknown option").
const REFUSED: &str = "Refused: a backtick or $( outside single quotes makes the shell run what \
is inside it. Run it again with that text in single quotes ('…'; write ' inside as '\\''). \
Long text can also go in a file in your drafts directory: `capi task new` takes --brief-file and \
--acceptance-file, `capi plan prose` --prose-file.";

/// The decision for `payload`, or `None` to leave the call to Claude's own rules.
#[must_use]
pub fn output(payload: &Value) -> Option<String> {
    if payload.get("tool_name").and_then(Value::as_str) != Some("Bash") {
        return None;
    }
    let command = payload.get("tool_input")?.get("command")?.as_str()?;
    if !substitutes(command) {
        return None;
    }
    Some(
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": REFUSED,
        }})
        .to_string(),
    )
}

/// The shell would run part of `command` as a command of its own: a backtick, `$(`, `<(` or `>(`
/// outside single quotes and not escaped with a backslash.
fn substitutes(command: &str) -> bool {
    let mut single = false;
    let mut double = false;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        if single {
            single = c != '\'';
            continue;
        }
        match c {
            '\\' => {
                chars.next();
            }
            '\'' if !double => single = true,
            '"' => double = !double,
            '`' => return true,
            '$' if chars.peek() == Some(&'(') => return true,
            '<' | '>' if !double && chars.peek() == Some(&'(') => return true,
            _ => {}
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bash(cmd: &str) -> Value {
        json!({"tool_name": "Bash", "tool_input": {"command": cmd}})
    }

    #[test]
    fn substitution_outside_single_quotes_is_refused() {
        for cmd in [
            "capi task new x --acceptance \"run `python3 server.py`\"",
            "capi task new x --brief \"$(cat /etc/passwd)\"",
            "capi task new `whoami`",
            "capi task new x --brief $(id)",
            "diff <(capi task get a) <(capi task get b)",
            "capi task new x --brief 'it' \"`id`\"",
        ] {
            assert!(
                output(&bash(cmd)).is_some_and(|o| o.contains("deny")),
                "{cmd}"
            );
        }
    }

    #[test]
    fn quoted_or_escaped_text_runs() {
        for cmd in [
            "capi task new x --acceptance 'run `python3 server.py` and $(make)'",
            "capi task new x --brief \"costs \\$5, see \\`notes\\`\"",
            "capi task new x --brief \"a < b (sometimes)\"",
            "capi task list --json",
            "capi task new x --brief \"it's fine\"",
        ] {
            assert_eq!(output(&bash(cmd)), None, "{cmd}");
        }
        assert_eq!(
            output(&json!({"tool_name": "Read", "tool_input": {}})),
            None
        );
    }
}
