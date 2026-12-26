//! `capi hook PreToolUse --plain-bash`: Captain's Bash may not run command substitution. Its
//! `capi` allow rule approved a `capi task new` whose double-quoted acceptance held a command in
//! backticks, and the shell ran that command in Captain's workspace (#752, Mac mini 12/21):
//! backticks and `$(` inside double quotes are code, not text.
//!
//! Its Bash runs `capi` and quick looks only. Under dontAsk Claude's own rules refused the rest;
//! since every role runs in auto mode (12/21) the classifier approves any harmless command, and
//! Captain measured a full disk itself, minutes long, instead of giving the work to a task
//! (Luke 12/22).

use serde_json::{Value, json};

/// `capi task set` has no file options, so single quotes come first (Mac mini 12/21: Captain tried
/// `--acceptance-file` on a set and got "unknown option").
const REFUSED: &str = "Refused: a backtick or $( outside single quotes makes the shell run what \
is inside it. Run it again with that text in single quotes ('…'; write ' inside as '\\''). \
Long text can also go in a file in your drafts directory: `capi task new` takes --brief-file and \
--acceptance-file, `capi plan prose` --prose-file.";

const NOT_YOURS: &str = "Refused: you coordinate; this command is work for a task, so do not try \
it another way. Your Bash runs capi, ls, cat, head, tail, wc and git status/log/show/diff (Read, \
Grep and Glob are there too; a PR's state is `capi source pr`, what it says and changes \
`capi captain read-pr <PR url>`). Create the task and start it: \
`capi task new '<title>' --phase approved --no-repo --brief '…' --acceptance '…'` (--repo <name> \
instead of --no-repo when it is about a repository), then `capi run start <id>`. If it changes or \
deletes something the person has not agreed to, have the task only look and report. Then tell the \
person in one short line.";

const NO_WAIT: &str = "Refused: waiting inside your turn leaves the person looking at a silent \
chat. End your turn; news of runs, tasks and answers reaches you as a message.";

/// Quick looks, and filters for what they print.
const LOOKS: &[&str] = &[
    "ls", "cat", "head", "tail", "wc", "pwd", "cd", "date", "echo", "printf", "true", "grep", "jq",
    "sort", "uniq", "cut", "tr",
];
const GIT_LOOKS: &[&str] = &["status", "log", "show", "diff", "rev-parse"];

/// The decision for `payload`, or `None` to leave the call to Claude's own rules.
#[must_use]
pub fn output(payload: &Value) -> Option<String> {
    if payload.get("tool_name").and_then(Value::as_str) != Some("Bash") {
        return None;
    }
    let command = payload.get("tool_input")?.get("command")?.as_str()?;
    let reason = if substitutes(command) {
        REFUSED
    } else {
        parts(command).iter().find_map(|p| refusal(p))?
    };
    Some(
        json!({"hookSpecificOutput": {
            "hookEventName": "PreToolUse",
            "permissionDecision": "deny",
            "permissionDecisionReason": reason,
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

/// The simple commands of `command`: cut at `;`, `|`, `&` and newlines outside quotes, except the
/// `&` of a redirection (`2>&1`, `&>f`).
pub(super) fn parts(command: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut quote = None;
    let mut chars = command.chars().peekable();
    let mut prev = ' ';
    while let Some(c) = chars.next() {
        let redirect = c == '&' && (prev == '>' || chars.peek() == Some(&'>'));
        if quote.is_none() && matches!(c, ';' | '|' | '&' | '\n') && !redirect {
            out.push(String::new());
            prev = c;
            continue;
        }
        let Some(cur) = out.last_mut() else { break };
        cur.push(c);
        match (quote, c) {
            (None | Some('"'), '\\') => cur.extend(chars.next()),
            (None, '\'' | '"') => quote = Some(c),
            (Some(q), _) if q == c => quote = None,
            _ => {}
        }
        prev = c;
    }
    out
}

/// Why Captain may not run this simple command, or `None` when it may.
fn refusal(part: &str) -> Option<&'static str> {
    let mut words = part.split_whitespace();
    let name = words.next()?;
    let mut args = words.filter(|w| !w.starts_with('-'));
    let ok = match name.rsplit('/').next().unwrap_or(name) {
        "capi" | "quoll" if args.next() == Some("wait") => return Some(NO_WAIT),
        "capi" | "quoll" => true,
        "git" => {
            // `git -C <dir> log`: the directory is not the subcommand.
            let dir = part.split_whitespace().nth(1) == Some("-C");
            args.nth(usize::from(dir))
                .is_some_and(|sub| GIT_LOOKS.contains(&sub))
        }
        look => LOOKS.contains(&look),
    };
    (!ok).then_some(NOT_YOURS)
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
    fn work_is_sent_to_a_task() {
        for cmd in [
            "df -h",
            "du -sh ~/* 2>/dev/null | sort -h",
            "ls ~ && du -sh ~",
            "capi task list; docker system df",
            "ls\nfind / -size +1G",
            "git gc",
            "git -C repo fetch",
            "sudo ls",
            "python3 -c 'print(1)'",
            "for d in *; do ls $d; done",
        ] {
            assert!(
                output(&bash(cmd)).is_some_and(|o| o.contains("capi task new")),
                "{cmd}"
            );
        }
    }

    #[test]
    fn waiting_inside_a_turn_is_refused() {
        let out = output(&bash("capi wait --any t_1:done --timeout 90s"));
        assert!(out.is_some_and(|o| o.contains("End your turn")));
        assert!(output(&bash("quoll wait --any t_1:done")).is_some());
        assert_eq!(output(&bash("capi task new 'wait for CI'")), None);
    }

    #[test]
    fn quick_looks_run() {
        for cmd in [
            "ls -la",
            "/opt/captain/bin/capi task list --json 2>&1 | jq '.items | length'",
            "capi task new 'clean; rm & du | df' --brief \"a; b\nc\"",
            "git status",
            "git -C repo log --oneline -5",
            "cd repo && git diff | head -50",
            "capi repos &> /dev/null",
            "quoll task list",
        ] {
            assert_eq!(output(&bash(cmd)), None, "{cmd}");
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
