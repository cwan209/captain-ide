//! What a permission card shows (#131): the command, the content to write or the edit as a diff,
//! capped so a large write can't flood the card. A Bash command is never capped (§22.9): a harmless
//! first half could otherwise hide an `rm` in the part left out. The text is agent-written: data,
//! never markup.

use serde_json::Value;

use crate::text::{js_len, js_prefix};

/// Room for a screenful of diff; past it the card says how much was left out. Bash is exempt.
pub const MAX_APPROVAL_CONTENT: usize = 4000;

/// In front of the summary line, so one-line lists still show it.
pub const OUTSIDE_SANDBOX_MARK: &str = "⚠ OUTSIDE SANDBOX · ";

fn s<'a>(v: &'a Value, key: &str) -> Option<&'a str> {
    v.get(key).and_then(Value::as_str)
}

fn prefixed(text: &str, mark: &str) -> String {
    text.split('\n')
        .map(|l| format!("{mark}{l}"))
        .collect::<Vec<_>>()
        .join("\n")
}

fn edit_diff(old: &str, new: &str) -> String {
    format!("{}\n{}", prefixed(old, "- "), prefixed(new, "+ "))
}

fn cap(text: &str) -> String {
    let len = js_len(text);
    if len <= MAX_APPROVAL_CONTENT {
        return text.to_owned();
    }
    let rest = len - MAX_APPROVAL_CONTENT;
    format!(
        "{}\n… ({rest} more characters not shown)",
        js_prefix(text, MAX_APPROVAL_CONTENT)
    )
}

/// Bash asks to leave its sandbox by setting `dangerouslyDisableSandbox` on the retry.
#[must_use]
pub fn is_outside_sandbox(tool: &str, input: Option<&Value>) -> bool {
    tool == "Bash"
        && input.and_then(|i| i.get("dangerouslyDisableSandbox")) == Some(&Value::Bool(true))
}

/// The part of a call the person needs to judge it, or "" when the summary says it all.
#[must_use]
pub fn approval_content(tool: &str, input: Option<&Value>) -> String {
    let null = Value::Null;
    let inp = input.filter(|v| v.is_object()).unwrap_or(&null);
    match tool {
        "Bash" => {
            let command = s(inp, "command").unwrap_or("");
            let why = s(inp, "description").map(|w| format!("({w})"));
            [Some(command.to_owned()), why]
                .into_iter()
                .flatten()
                .filter(|p| !p.is_empty())
                .collect::<Vec<_>>()
                .join("\n")
        }
        "Write" => s(inp, "content").unwrap_or("").to_owned(),
        "Edit" => edit_diff(
            s(inp, "old_string").unwrap_or(""),
            s(inp, "new_string").unwrap_or(""),
        ),
        "MultiEdit" => inp
            .get("edits")
            .and_then(Value::as_array)
            .map(|edits| {
                edits
                    .iter()
                    .map(|e| {
                        edit_diff(
                            s(e, "old_string").unwrap_or(""),
                            s(e, "new_string").unwrap_or(""),
                        )
                    })
                    .collect::<Vec<_>>()
                    .join("\n…\n")
            })
            .unwrap_or_default(),
        "NotebookEdit" => s(inp, "new_source").unwrap_or("").to_owned(),
        _ => input
            .map(|i| serde_json::to_string_pretty(i).unwrap_or_default())
            .unwrap_or_default(),
    }
}

/// The card body: the summary line (marked when the call leaves the sandbox), then the content,
/// unless the summary already shows all of it.
#[must_use]
pub fn approval_body(tool: &str, input: Option<&Value>, summary: &str) -> String {
    // A trailing newline would only show as an empty last line.
    let full = approval_content(tool, input);
    let full = full.trim_end_matches('\n');
    // The person approves what runs, so they must see all of it, however long.
    let content = if tool == "Bash" {
        full.to_owned()
    } else {
        cap(full)
    };
    let first = if is_outside_sandbox(tool, input) {
        format!("{OUTSIDE_SANDBOX_MARK}{summary}")
    } else {
        summary.to_owned()
    };
    if !content.is_empty() && !summary.ends_with(&format!(": {content}")) {
        format!("{first}\n\n{content}")
    } else {
        first
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn bash_command_is_shown_whole_past_the_cap() {
        let harmless = "echo ok; ".repeat(MAX_APPROVAL_CONTENT / 9 + 10);
        let command = format!("{harmless}rm -rf ~");
        let input = json!({ "command": command });
        let body = approval_body("Bash", Some(&input), "Bash");
        assert!(
            body.ends_with("rm -rf ~"),
            "tail hidden: …{}",
            &body[body.len() - 40..]
        );
        assert!(!body.contains("more characters not shown"));
    }

    #[test]
    fn write_content_is_still_capped() {
        let input = json!({ "file_path": "/a", "content": "x".repeat(MAX_APPROVAL_CONTENT + 50) });
        let body = approval_body("Write", Some(&input), "Write: /a");
        assert!(body.ends_with("… (50 more characters not shown)"));
    }

    #[test]
    fn edit_and_notebook_content_are_still_capped() {
        let long = "y".repeat(MAX_APPROVAL_CONTENT);
        let edit = json!({ "old_string": "a", "new_string": long });
        assert!(
            approval_body("Edit", Some(&edit), "Edit: /a").contains("more characters not shown")
        );
        let nb = json!({ "new_source": long.clone() + "zz" });
        assert!(
            approval_body("NotebookEdit", Some(&nb), "NotebookEdit")
                .ends_with("… (2 more characters not shown)")
        );
    }
}
