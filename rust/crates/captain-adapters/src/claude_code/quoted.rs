//! A line that cannot be followed word by word, without the texts in it that nothing runs. An agent
//! wrote a task whose text spoke of `gh pr comment`, and the command was refused as if it posted
//! (real Claude, 12/25).

use std::sync::LazyLock;

use regex::Regex;

/// Programs that run what a text says, in any place of the line.
static RUNS: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(concat!(
        r"\b(?:ba|z|da|k)?sh\b|\b(?:eval|env|xargs|g?timeout|time|nohup|nice|command|exec|source",
        r"|python[\d.]*|node|deno|bun|perl|ruby|php|osascript|watch|parallel|script|alias)\b",
        // A command that stands in a variable, and a file that is run.
        r"|(?:^|[;&|(\n])\s*(?:\$[^(]|\.)"
    ))
    .ok()
});

/// `line` with every quoted text of several words left empty; `None` when one of them may be run, or
/// when it is not certain where one ends.
pub(super) fn without_texts(line: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        if let Some(doc) = rest.strip_prefix("<<'") {
            rest = after_document(doc)?;
            out.push('\n');
            continue;
        }
        // Any other document, and a remark: a quote mark in them opens nothing.
        if rest.starts_with("<<")
            || (c == '#' && out.chars().last().is_none_or(char::is_whitespace))
        {
            return None;
        }
        rest = &rest[c.len_utf8()..];
        let text = match c {
            '\'' => {
                let (text, after) = rest.split_once('\'')?;
                rest = after;
                text
            }
            '"' => {
                let end = end_of(rest)?;
                let text = &rest[..end];
                rest = &rest[end + 1..];
                text
            }
            '\\' => {
                let next = rest.chars().next()?;
                rest = &rest[next.len_utf8()..];
                out.extend([c, next]);
                continue;
            }
            c => {
                out.push(c);
                continue;
            }
        };
        // One word may be the address that is written to; GraphQL says in its text what it does.
        if !text.contains(char::is_whitespace) || text.contains("mutation") {
            out.push_str(text);
        }
    }
    let runs = RUNS.as_ref().is_none_or(|re| re.is_match(&out));
    (!runs).then_some(out)
}

/// What follows a document whose end is named at the start of `doc`: the rest of the first line, too,
/// so there must be none.
fn after_document(doc: &str) -> Option<&str> {
    let (end, body) = doc.split_once("'\n")?;
    if end.is_empty() || end.contains(['\'', '\n']) {
        return None;
    }
    let mut at = 0;
    for l in body.split_inclusive('\n') {
        if l.trim_end_matches('\n') == end {
            return Some(&body[at + l.len()..]);
        }
        at += l.len();
    }
    None
}

/// Where the text in double quotes ends that `rest` starts with; `None` when the shell runs a
/// command in it. `"$(cat <<'EOF' … EOF)"` only prints.
fn end_of(rest: &str) -> Option<usize> {
    if let Some(doc) = rest.strip_prefix("$(cat <<'") {
        let after = after_document(doc)?.trim_start().strip_prefix(")\"")?;
        return Some(rest.len() - after.len() - 1);
    }
    let mut chars = rest.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some(i),
            '\\' => {
                chars.next();
            }
            '`' => return None,
            '$' if rest[i + 1..].starts_with('(') => return None,
            _ => {}
        }
    }
    None
}
