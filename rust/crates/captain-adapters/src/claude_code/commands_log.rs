//! The commands of a session, whole, from its transcript. `session_log` keeps one short line of
//! each: enough to show, too little to tell which steps several tasks have in common.

use std::collections::HashMap;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::text::{js_len, js_prefix};
use crate::types::SessionCommand;

const MAX_COMMAND: usize = 4000;
pub(crate) const MAX_COMMANDS: usize = 500;

/// Commands are kept longer than the agent's own log. What looks like a secret is not.
static SECRETS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?i)(\b[a-z0-9_-]*(?:token|secret|password|passwd|api[_-]?key|access[_-]?key)[a-z0-9_-]*",
        r#"["']?\s*[=:]\s*|--(?:token|password|secret|api-key)\s+|\b(?:bearer|basic)\s+)"#,
        r#"("[^"$]+"|'[^'$]+'|[^\s"'$@&;|)]+)"#,
    ))
    .ok()
});
static IN_ADDRESS: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(://[^\s/:@]*:)[^\s/@]+@").ok());
static KEYS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"\b(?:gh[a-z]_|github_pat_|sk-|xox[a-z]-|AKIA)[A-Za-z0-9_-]{12,}").ok()
});

fn without_secrets(command: &str) -> String {
    let mut out = command.to_owned();
    if let Some(re) = SECRETS.as_ref() {
        out = re.replace_all(&out, "$1***").into_owned();
    }
    if let Some(re) = IN_ADDRESS.as_ref() {
        out = re.replace_all(&out, "$1***@").into_owned();
    }
    if let Some(re) = KEYS.as_ref() {
        out = re.replace_all(&out, "***").into_owned();
    }
    out
}

fn text<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn items(rec: &Value) -> impl Iterator<Item = &Value> {
    rec.get("message")
        .and_then(|m| m.get("content"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
}

/// A command as it is kept.
pub(crate) fn kept(command: &str) -> String {
    // Masked first: cut in two, a secret is no longer known as one.
    let command = without_secrets(command);
    if js_len(&command) > MAX_COMMAND {
        return format!("{}…", js_prefix(&command, MAX_COMMAND));
    }
    command
}

#[must_use]
pub fn commands(log: &str) -> Vec<SessionCommand> {
    let mut out: Vec<SessionCommand> = Vec::new();
    let mut waiting: HashMap<String, usize> = HashMap::new();
    for rec in log
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
    {
        if rec.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let Some(at) = text(&rec, "timestamp") else {
            continue;
        };
        for item in items(&rec) {
            match text(item, "type") {
                Some("tool_use") if out.len() < MAX_COMMANDS => {
                    let Some(command) = item.get("input").and_then(|i| text(i, "command")) else {
                        continue;
                    };
                    if let Some(id) = text(item, "id") {
                        waiting.insert(id.to_owned(), out.len());
                    }
                    out.push(SessionCommand {
                        start: at.to_owned(),
                        end: at.to_owned(),
                        command: kept(command),
                        ok: None,
                    });
                }
                Some("tool_result") => {
                    let found = text(item, "tool_use_id").and_then(|id| waiting.remove(id));
                    if let Some(c) = found.and_then(|i| out.get_mut(i)) {
                        at.clone_into(&mut c.end);
                        let failed = item.get("is_error").and_then(Value::as_bool) == Some(true);
                        c.ok = Some(!failed);
                    }
                }
                _ => {}
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_command_is_kept_whole_with_its_end() {
        let script = format!("cat > look.sh <<'EOF'\n{}\nEOF", "x".repeat(1000));
        let log = [
            json!({"type": "assistant", "timestamp": "2026-12-25T01:00:00.000Z", "message": {"content": [
                {"type": "tool_use", "id": "a", "name": "Bash", "input": {"command": script}},
                {"type": "tool_use", "id": "b", "name": "Read", "input": {"file_path": "/x"}}]}}),
            json!({"type": "user", "timestamp": "2026-12-25T01:00:03.000Z", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "a", "is_error": true}]}}),
            json!({"type": "assistant", "isSidechain": true, "timestamp": "2026-12-25T01:00:04.000Z",
                "message": {"content": [{"type": "tool_use", "id": "c", "input": {"command": "ls"}}]}}),
        ]
        .map(|l| l.to_string())
        .join("\nnot json\n");
        let got = commands(&log);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].command, script);
        assert_eq!(got[0].end, "2026-12-25T01:00:03.000Z");
        assert_eq!(got[0].ok, Some(false));
    }

    #[test]
    fn secrets_are_not_kept() {
        for (given, kept) in [
            (
                "GITHUB_TOKEN=ghp_abcdefghijklmnop gh pr list",
                "GITHUB_TOKEN=*** gh pr list",
            ),
            (
                "curl -H 'Authorization: Bearer abc.def' https://x",
                "curl -H 'Authorization: Bearer ***' https://x",
            ),
            (
                "curl -d '{\"password\": \"hunter2\"}' x",
                "curl -d '{\"password\": ***}' x",
            ),
            ("mysql --password hunter2", "mysql --password ***"),
            (
                "psql postgres://me:pw@host/db",
                "psql postgres://me:***@host/db",
            ),
            ("echo sk-ant-REDACTED", "echo ***"),
        ] {
            assert_eq!(without_secrets(given), kept);
        }
        for same in [
            "API_KEY=$KEY npm start",
            "npm run seed && PORT=4100 npm start",
            "capi browser open http://localhost:4100/staff.html",
            "wc -w tokens.md",
            "git log --oneline | head -3",
        ] {
            assert_eq!(without_secrets(same), same);
        }
    }
}
