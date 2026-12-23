//! Where a name is defined, found by searching the text: no index and no language server, so there
//! may be several candidates, or none, and then the places that use it are shown. No GPUI here.

use std::ops::Range;

use serde::Deserialize;
use serde_json::json;

use crate::views::Call;

/// Lines asked for: more is a search to narrow down, not a list to read.
pub const LINES_MAX: usize = 200;

/// Words that come right before the name they define, in the languages people use here.
const KEYWORDS: &str = "fn|func|fun|function|def|class|struct|enum|trait|interface|type|module|mod\
|const|static|let|var|val|message|service|macro_rules!";

/// A line of a file, as `code.search` found it.
#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Place {
    pub path: String,
    pub line: u32,
    pub text: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Found {
    pub items: Vec<Place>,
    pub truncated: bool,
}

const fn in_name(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii()
}

/// The name around byte `at` of a line; `None` on anything else, a number too.
#[must_use]
pub fn name_at(line: &str, at: usize) -> Option<Range<usize>> {
    let b = line.as_bytes();
    if !in_name(*b.get(at)?) {
        return None;
    }
    let start = b[..at]
        .iter()
        .rposition(|b| !in_name(*b))
        .map_or(0, |i| i + 1);
    let end = b[at..]
        .iter()
        .position(|b| !in_name(*b))
        .map_or(b.len(), |i| at + i);
    (!b[start].is_ascii_digit()).then_some(start..end)
}

/// Text as typed in the filter box. Case matters only when a capital was typed.
#[must_use]
pub fn text_call(task: &str, typed: &str) -> Call {
    let any_case = !typed.chars().any(char::is_uppercase);
    Call::new(
        "code.search",
        json!({"taskId": task, "query": typed, "ignoreCase": any_case, "limit": LINES_MAX}),
    )
}

fn regex_call(task: &str, query: &str) -> Call {
    Call::new(
        "code.search",
        json!({"taskId": task, "query": query, "regex": true, "limit": LINES_MAX}),
    )
}

/// Lines that look like the definition of `name`. No `\b`: git's own regex does not have it on
/// every system. The brackets are a Go method's receiver.
#[must_use]
pub fn definition_call(task: &str, name: &str) -> Call {
    let query = format!(
        "(^|[^A-Za-z0-9_])({KEYWORDS})[[:space:]]+(\\([^)]*\\)[[:space:]]*)?(mut[[:space:]]+)?{name}([^A-Za-z0-9_]|$)"
    );
    regex_call(task, &query)
}

/// Every line with `name` as a whole word.
#[must_use]
pub fn uses_call(task: &str, name: &str) -> Call {
    regex_call(task, &format!("(^|[^A-Za-z0-9_]){name}([^A-Za-z0-9_]|$)"))
}

/// Whether the line gives a variable its name, which only means something near it.
fn is_variable(text: &str, name: &str) -> bool {
    text.match_indices(name).any(|(i, _)| {
        let before = text[..i].trim_end();
        let before = before.strip_suffix(" mut").unwrap_or(before);
        matches!(
            before.rsplit(|c: char| !c.is_alphanumeric()).next(),
            Some("let" | "var" | "val")
        )
    })
}

/// The definitions worth going to from a click on `name` at `path`:`line`: the variable defined
/// closest above in that file, else everything that is not a variable. The clicked line is none.
#[must_use]
pub fn definitions(found: Vec<Place>, name: &str, path: &str, line: u32) -> Vec<Place> {
    let (variables, others): (Vec<Place>, Vec<Place>) = found
        .into_iter()
        .filter(|p| p.path != path || p.line != line)
        .partition(|p| is_variable(&p.text, name));
    let near = variables
        .into_iter()
        .filter(|p| p.path == path && p.line < line)
        .max_by_key(|p| p.line);
    match near {
        Some(p) if others.is_empty() => vec![p],
        _ => others,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn place(path: &str, line: u32, text: &str) -> Place {
        Place {
            path: path.into(),
            line,
            text: text.into(),
        }
    }

    #[test]
    fn a_name_is_whole_and_not_a_number() {
        let line = "let a_b = f2(10); // 名字";
        assert_eq!(name_at(line, 5), Some(4..7));
        assert_eq!(name_at(line, 10), Some(10..12));
        assert_eq!(name_at(line, 13), None);
        assert_eq!(name_at(line, 8), None);
        assert_eq!(name_at(line, 999), None);
        assert_eq!(name_at(line, 21).map(|r| &line[r]), Some("名字"));
    }

    #[test]
    fn a_capital_makes_case_matter() {
        assert_eq!(text_call("t", "retry").params["ignoreCase"], true);
        assert_eq!(text_call("t", "Retry").params["ignoreCase"], false);
    }

    #[test]
    fn functions_everywhere_but_variables_only_just_above() {
        let found = || {
            vec![
                place("a.rs", 3, "    let mut send = 1;"),
                place("a.rs", 9, "    let send = 2;"),
                place("a.rs", 30, "    let send = 3;"),
                place("b.rs", 4, "    var send = 4"),
            ]
        };
        assert_eq!(
            definitions(found(), "send", "a.rs", 12),
            [found().remove(1)]
        );
        assert!(definitions(found(), "send", "c.rs", 12).is_empty());
        let mut all = found();
        all.push(place("c.rs", 1, "pub fn send() {"));
        let only = [place("c.rs", 1, "pub fn send() {")];
        assert_eq!(definitions(all.clone(), "send", "a.rs", 12), only);
        // Clicked on the definition itself: nowhere to go.
        assert!(definitions(only.to_vec(), "send", "c.rs", 1).is_empty());
    }
}
