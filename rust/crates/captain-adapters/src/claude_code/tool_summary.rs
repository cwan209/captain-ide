//! One line per tool call for humans ("Bash: gh pr create → owner/repo#12"), plus the facts worth
//! acting on (a PR URL) without parsing raw tool output.

use std::sync::LazyLock;

use regex::Regex;
use serde_json::Value;

use crate::text::{js_len, js_prefix};
use crate::types::{Ref, RefKind};

const MAX_SUMMARY: usize = 160;

static PR_URL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"https://github\.com/[\w.-]+/[\w.-]+/pull/\d+").ok());
/// `gh pr create` run as a command, not named in an argument: at the start of the line or after a
/// separator, with variables set before it if need be.
static PR_CREATE: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(r"(?m)(?:^|[;&|(])\s*(?:\w+=\S*\s+)*gh\s+pr\s+(?:create|new)(?:\s|$)").ok()
});
static SPACES: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\s+").ok());

#[derive(Debug, Clone, PartialEq)]
pub struct Summary {
    pub summary: String,
    pub ok: Option<bool>,
    pub refs: Option<Vec<Ref>>,
    /// The PR the call opened.
    pub opened_pr: Option<String>,
}

fn s<'a>(v: Option<&'a Value>, key: &str) -> Option<&'a str> {
    v.and_then(|v| v.get(key))
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty())
}

pub(crate) fn one_line(text: &str) -> String {
    let first = text.split('\n').next().unwrap_or("");
    let flat = SPACES.as_ref().map_or_else(
        || first.to_owned(),
        |re| re.replace_all(first, " ").into_owned(),
    );
    let flat = flat.trim();
    if js_len(flat) > MAX_SUMMARY {
        format!("{}…", js_prefix(flat, MAX_SUMMARY - 1))
    } else {
        flat.to_owned()
    }
}

/// Text a tool returned, from the shapes Claude uses (string, {stdout}, {content}, [{text}]).
fn response_text(resp: Option<&Value>) -> String {
    match resp {
        Some(Value::String(t)) => t.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|i| s(Some(i), "text"))
            .collect::<Vec<_>>()
            .join("\n"),
        Some(obj @ Value::Object(_)) => ["stdout", "output", "content", "result"]
            .iter()
            .filter_map(|k| s(Some(obj), k))
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

/// The PR a call that worked opened. `gh pr create` prints its URL; output with several says
/// nothing about which one is new.
fn opened_pr(name: &str, input: Option<&Value>, refs: &[Ref]) -> Option<String> {
    let creates = if name == "Bash" {
        let command = s(input, "command")?;
        PR_CREATE.as_ref().is_some_and(|re| re.is_match(command))
    } else {
        name.starts_with("mcp__") && name.ends_with("create_pull_request")
    };
    let mut prs = refs.iter().filter(|r| r.kind == RefKind::Pr);
    match (creates, prs.next(), prs.next()) {
        (true, Some(pr), None) => Some(pr.value.clone()),
        _ => None,
    }
}

#[must_use]
pub fn summarize_tool(name: &str, input: Option<&Value>, response: Option<&Value>) -> Summary {
    let inp = input.filter(|v| v.is_object());
    let mut subject = [
        "command",
        "file_path",
        "notebook_path",
        "path",
        "pattern",
        "url",
        "description",
    ]
    .iter()
    .find_map(|k| s(inp, k))
    .map(str::to_owned);
    let mut refs: Vec<Ref> = Vec::new();
    let text = response_text(response);
    if let Some(re) = PR_URL.as_ref() {
        for m in re.find_iter(&text) {
            if !refs.iter().any(|r| r.value == m.as_str()) {
                refs.push(Ref {
                    kind: RefKind::Pr,
                    value: m.as_str().to_owned(),
                });
            }
        }
    }
    if let Some(file) = s(inp, "file_path")
        && matches!(name, "Edit" | "Write" | "MultiEdit")
    {
        refs.push(Ref {
            kind: RefKind::File,
            value: file.to_owned(),
        });
    }
    if let (Some(sub), Some(pr)) = (&subject, refs.iter().find(|r| r.kind == RefKind::Pr)) {
        let short = pr
            .value
            .replacen("https://github.com/", "", 1)
            .replacen("/pull/", "#", 1);
        subject = Some(format!("{} → {short}", one_line(sub)));
    }
    // PostToolUse fires only for calls that succeeded and most tools carry no success flag, so
    // only an explicit error marker means failed. No response at all: no outcome yet.
    let ok = response.map(|r| {
        let o = r.as_object();
        let flag = |k: &str, v: bool| o.and_then(|o| o.get(k)) == Some(&Value::Bool(v));
        !(flag("is_error", true) || flag("success", false) || flag("interrupted", true))
    });
    let opened_pr = if ok == Some(true) {
        opened_pr(name, inp, &refs)
    } else {
        None
    };
    Summary {
        opened_pr,
        summary: subject.map_or_else(|| name.to_owned(), |s| format!("{name}: {}", one_line(&s))),
        ok,
        refs: (!refs.is_empty()).then_some(refs),
    }
}

/// "Bash: ls x — failed: Exit code 1".
#[must_use]
pub fn summarize_tool_failure(name: &str, input: Option<&Value>, error: &str) -> Summary {
    let base = summarize_tool(name, input, None);
    let why = one_line(error);
    Summary {
        summary: if why.is_empty() {
            format!("{} — failed", base.summary)
        } else {
            format!("{} — failed: {why}", base.summary)
        },
        ok: Some(false),
        refs: base.refs,
        opened_pr: None,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn opened(name: &str, command: &str, out: &Value) -> Option<String> {
        summarize_tool(name, Some(&json!({ "command": command })), Some(out)).opened_pr
    }

    #[test]
    fn only_the_call_that_opened_a_pr_says_so() {
        let url = "https://github.com/acme/app/pull/9";
        let out = json!({ "stdout": format!("{url}\n"), "interrupted": false });
        let mine = Some(url.to_owned());
        for command in [
            "gh pr create --fill",
            "git push -u origin x && gh pr create --title a --body b",
            "cd app\nGH_PAGER=cat gh pr new -f",
        ] {
            assert_eq!(opened("Bash", command, &out), mine, "{command}");
        }
        assert_eq!(opened("mcp__github__create_pull_request", "", &out), mine);
        for command in [
            "gh pr view 9",
            "echo 'never use gh pr create'",
            "gh pr created",
        ] {
            assert_eq!(opened("Bash", command, &out), None, "{command}");
        }
        assert_eq!(opened("Read", "gh pr create", &out), None);
        let two = json!({ "stdout": format!("{url} https://github.com/acme/app/pull/3") });
        assert_eq!(opened("Bash", "gh pr create; gh pr list", &two), None);
        assert_eq!(
            opened("Bash", "gh pr create", &json!({ "stdout": "" })),
            None
        );
        let failed = json!({ "stdout": url, "is_error": true });
        assert_eq!(opened("Bash", "gh pr create", &failed), None);
    }
}
