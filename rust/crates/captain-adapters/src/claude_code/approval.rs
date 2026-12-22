//! What a permission card shows (#131): the command, the content to write or the edit as a diff,
//! capped so a large write can't flood the card. A Bash command is never capped (§22.9): a harmless
//! first half could otherwise hide an `rm` in the part left out. The text is agent-written: data,
//! never markup.

use std::fmt::Write as _;

use serde_json::Value;

use crate::text::{js_len, js_prefix};

/// Room for a screenful of diff; past it the card says how much was left out. Bash is exempt.
pub const MAX_APPROVAL_CONTENT: usize = 4000;

/// Room for what the agent says a command is for.
const MAX_PURPOSE: usize = 200;

/// In front of the summary line, so one-line lists still show it.
pub const OUTSIDE_SANDBOX_MARK: &str = "⚠ OUTSIDE SANDBOX · ";

/// In front of the summary when a sandboxed command asks to reach hosts its sandbox blocks.
pub const NEW_HOSTS_MARK: &str = "⚠ NEW HOSTS · ";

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

/// Characters that change how a line looks without being seen: they reorder text, take no room or
/// move the cursor. The card names them instead. Joiners inside emoji and words stay.
fn visible(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let hidden = matches!(c,
            '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}'
                | '\u{2028}' | '\u{2029}' | '\u{2060}'..='\u{206f}' | '\u{feff}'
                | '\u{e0000}'..='\u{e007f}');
        let line_end = c == '\r' && chars.peek() == Some(&'\n');
        if hidden || (c.is_control() && !matches!(c, '\n' | '\t') && !line_end) {
            let _ = write!(out, "<U+{:04X}>", u32::from(c));
        } else if !line_end {
            out.push(c);
        }
    }
    out
}

/// Room for a path in the first line; a longer one keeps its end, where the file name is.
const MAX_PATH: usize = 120;

/// The first line and what stands above the content for a tool that changes a file: which file, and
/// what the content alone does not say.
fn file_change(tool: &str, input: Option<&Value>) -> Option<(String, Vec<String>)> {
    if !matches!(tool, "Write" | "Edit" | "MultiEdit" | "NotebookEdit") {
        return None;
    }
    let inp = input?;
    let path = s(inp, "file_path").or_else(|| s(inp, "notebook_path"))?;
    let path = path.replace('\n', "<U+000A>");
    let mut notes = Vec::new();
    let count = path.chars().count();
    let short = if count > MAX_PATH {
        notes.push(format!("File: {path}"));
        let start: String = path.chars().take(MAX_PATH / 3).collect();
        let end: String = path.chars().skip(count - MAX_PATH * 2 / 3).collect();
        format!("{start}…{end}")
    } else {
        path
    };
    let all = |e: &Value| e.get("replace_all") == Some(&Value::Bool(true));
    if all(inp) {
        notes.push("Replaces every match in the file.".to_owned());
    }
    for (i, _) in inp
        .get("edits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(_, e)| all(e))
    {
        notes.push(format!("Edit {} replaces every match in the file.", i + 1));
    }
    if tool == "NotebookEdit" {
        let cell = s(inp, "cell_id").unwrap_or("(not named)");
        notes.push(match s(inp, "edit_mode") {
            Some("delete") => format!("Deletes cell {cell}."),
            Some("insert") => format!("Inserts a cell after cell {cell}."),
            _ => format!("Replaces cell {cell}."),
        });
    }
    Some((format!("{tool}: {short}"), notes))
}

/// The extra network hosts a sandboxed Bash command asks for (Claude 2.1.353 retries a blocked
/// fetch with `allowed_domains` instead of leaving the sandbox).
#[must_use]
pub fn extra_hosts(tool: &str, input: Option<&Value>) -> Vec<String> {
    if tool != "Bash" {
        return Vec::new();
    }
    match input.and_then(|i| i.get("allowed_domains")) {
        Some(Value::Array(a)) => a
            .iter()
            .map(|h| h.as_str().map_or_else(|| h.to_string(), str::to_owned))
            .collect(),
        Some(Value::String(h)) if !h.is_empty() => vec![h.clone()],
        _ => Vec::new(),
    }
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
        "Bash" => s(inp, "command").unwrap_or("").to_owned(),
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

/// The summary already shows a call's one argument whole, such as the path of a Read: its JSON
/// below would only say it twice (Mac mini 12/22).
fn said_by(tool: &str, summary: &str, input: Option<&Value>) -> bool {
    // For any other tool the argument's name is part of what the person judges.
    if !matches!(tool, "Read" | "Glob" | "Grep" | "WebSearch") {
        return false;
    }
    let Some(args) = input.and_then(Value::as_object) else {
        return false;
    };
    let mut values = args.values();
    matches!(
        (values.next(), values.next()),
        (Some(Value::String(v)), None) if !v.is_empty() && summary.ends_with(&format!(": {v}"))
    )
}

/// What the agent says a Bash command is for, on one line and short enough not to push the command
/// itself out of view.
fn purpose(input: Option<&Value>) -> Option<String> {
    let text = input.and_then(|i| s(i, "description"))?;
    let line = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if js_len(&line) > MAX_PURPOSE {
        return Some(format!("{}…", js_prefix(&line, MAX_PURPOSE - 1)));
    }
    (!line.is_empty()).then_some(line)
}

/// The card body: one line that says what it is (marked when the call leaves the sandbox), then the
/// content, unless that line already shows all of it. A Bash command that comes with a description
/// leads with it and shows the command once, below (Luke 12/22: the card printed it twice).
#[must_use]
pub fn approval_body(tool: &str, input: Option<&Value>, summary: &str) -> String {
    visible(&body(tool, input, summary))
}

fn body(tool: &str, input: Option<&Value>, summary: &str) -> String {
    if let Some((first, mut parts)) = file_change(tool, input) {
        let content = approval_content(tool, input);
        let content = content.trim_end_matches('\n');
        if !content.is_empty() {
            if !parts.is_empty() {
                parts.push(String::new());
            }
            parts.push(cap(content));
        }
        return if parts.is_empty() {
            first
        } else {
            format!("{first}\n\n{}", parts.join("\n"))
        };
    }
    // A trailing newline would only show as an empty last line.
    let full = approval_content(tool, input);
    let full = full.trim_end_matches('\n');
    // The person approves what runs, so they must see all of it, however long.
    let content = if tool == "Bash" {
        full.to_owned()
    } else if said_by(tool, summary, input) {
        String::new()
    } else {
        cap(full)
    };
    let hosts = extra_hosts(tool, input);
    let said = if tool == "Bash" && !content.is_empty() {
        purpose(input)
    } else {
        None
    };
    // Shortened or cut at its first line, the summary would only repeat the start of the command.
    let summary = match &said {
        Some(p) => p,
        None if tool == "Bash" && !summary.ends_with(&content) => "Bash",
        None => summary,
    };
    let first = if is_outside_sandbox(tool, input) {
        format!("{OUTSIDE_SANDBOX_MARK}{summary}")
    } else if !hosts.is_empty() {
        format!("{NEW_HOSTS_MARK}{summary}")
    } else {
        summary.to_owned()
    };
    let content = if hosts.is_empty() {
        content
    } else {
        format!("{content}\nNetwork: {}", hosts.join(", "))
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
    fn a_bash_card_leads_with_the_purpose_and_shows_the_command_once() {
        let mut input = json!({
            "command": "gh pr comment 12 --body hi",
            "description": "Comment on\nthe PR",
            "dangerouslyDisableSandbox": true,
        });
        let summary = "Bash: gh pr comment 12 --body hi";
        assert_eq!(
            approval_body("Bash", Some(&input), summary),
            "⚠ OUTSIDE SANDBOX · Comment on the PR\n\ngh pr comment 12 --body hi"
        );
        input["description"] = json!("x".repeat(500));
        let body = approval_body("Bash", Some(&input), summary);
        assert!(body.lines().next().is_some_and(|l| js_len(l) < 230));
        assert!(body.ends_with("\n\ngh pr comment 12 --body hi"));

        input = json!({ "command": "gh pr comment 12 --body hi" });
        assert_eq!(approval_body("Bash", Some(&input), summary), summary);
        input = json!({ "command": "cd x &&\nrm -rf y" });
        assert_eq!(
            approval_body("Bash", Some(&input), "Bash: cd x &&"),
            "Bash\n\ncd x &&\nrm -rf y"
        );
    }

    #[test]
    fn a_lone_argument_the_summary_shows_is_not_repeated() {
        let mut input = json!({ "file_path": "/a/b.md" });
        assert_eq!(
            approval_body("Read", Some(&input), "Read: /a/b.md"),
            "Read: /a/b.md"
        );
        // Shortened, or with more to judge, all of it shows.
        assert!(approval_body("Read", Some(&input), "Read: /a/…").contains("file_path"));
        assert!(approval_body("Odd", Some(&input), "Odd: /a/b.md").contains("file_path"));
        input["limit"] = json!(5);
        assert!(approval_body("Read", Some(&input), "Read: /a/b.md").contains("limit"));
    }

    #[test]
    fn a_file_change_says_which_file_and_what_happens_to_it() {
        let card = |tool: &str, input: Value| approval_body(tool, Some(&input), tool);
        assert_eq!(
            card(
                "NotebookEdit",
                json!({ "notebook_path": "/a/n.ipynb", "cell_id": "c1", "edit_mode": "delete", "new_source": "" })
            ),
            "NotebookEdit: /a/n.ipynb\n\nDeletes cell c1."
        );
        assert_eq!(
            card(
                "Edit",
                json!({ "file_path": "/a", "old_string": "x", "new_string": "y", "replace_all": true })
            ),
            "Edit: /a\n\nReplaces every match in the file.\n\n- x\n+ y"
        );
        let edits = json!([{ "old_string": "a", "new_string": "b" }, { "old_string": "c", "new_string": "d", "replace_all": true }]);
        assert!(
            card("MultiEdit", json!({ "file_path": "/a", "edits": edits }))
                .contains("Edit 2 replaces every match")
        );
        let path = format!("/{}/prod.env", "deep/".repeat(60));
        let body = card("Write", json!({ "file_path": path, "content": "x" }));
        let first = body.lines().next().unwrap_or_default();
        assert!(
            first.ends_with("/prod.env") && first.chars().count() < 140,
            "{first}"
        );
        assert!(body.contains(&format!("\nFile: {path}\n")), "{body}");
        assert_eq!(
            card("Write", json!({ "file_path": "/a", "content": "" })),
            "Write: /a"
        );
    }

    #[test]
    fn hidden_characters_are_named() {
        let input = json!({ "command": "echo a\u{202e}b\u{200b}\u{1b}[2K\rc\r\n\td 👩\u{200d}💻" });
        assert_eq!(
            approval_body("Bash", Some(&input), "Bash"),
            "Bash\n\necho a<U+202E>b<U+200B><U+001B>[2K<U+000D>c\n\td 👩\u{200d}💻"
        );
    }

    #[test]
    fn extra_hosts_are_marked_and_listed() {
        let input =
            json!({ "command": "curl -sI https://pypi.org", "allowed_domains": ["pypi.org"] });
        let body = approval_body("Bash", Some(&input), "Bash");
        assert!(body.starts_with(NEW_HOSTS_MARK), "{body}");
        assert!(body.ends_with("\nNetwork: pypi.org"), "{body}");
        assert!(extra_hosts("Bash", Some(&json!({ "allowed_domains": [] }))).is_empty());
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
