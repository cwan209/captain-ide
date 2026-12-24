//! Where a name is defined, found by searching the text: no index and no language server, so there
//! may be several candidates, or none, and then the places that use it are shown. No GPUI here.

use std::ops::Range;

use serde::Deserialize;
use serde_json::json;

use crate::views::Call;

/// Lines asked for: more is a search to narrow down, not a list to read.
pub const LINES_MAX: usize = 200;

/// The most `code.search` gives: these are not listed, the closest one is picked.
const VARIABLES_MAX: usize = 2000;

/// Words that come right before the name they define, in the languages people use here.
const KEYWORDS: &str = "fn|func|fun|function|def|class|struct|enum|trait|interface|type|module|mod\
|const|static|message|service|macro_rules!";

/// The same for a variable, which only means something near it.
const VARIABLES: &str = "let|var|val";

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

/// No `\b`: git's own regex does not have it on every system. The brackets are a Go method's
/// receiver.
fn defines(keywords: &str, name: &str) -> String {
    format!(
        "(^|[^A-Za-z0-9_])({keywords})[[:space:]]+(\\([^)]*\\)[[:space:]]*)?(mut[[:space:]]+)?{name}([^A-Za-z0-9_]|$)"
    )
}

/// Lines that look like the definition of `name`, variables left out: a common name has more of
/// those than a search lists, and they would crowd out the one asked for.
#[must_use]
pub fn definition_call(task: &str, name: &str) -> Call {
    regex_call(task, &defines(KEYWORDS, name))
}

/// Variables called `name` in the file at `path`.
#[must_use]
pub fn variable_call(task: &str, name: &str, path: &str) -> Call {
    let mut call = regex_call(task, &defines(VARIABLES, name));
    call.params["prefix"] = path.into();
    call.params["limit"] = VARIABLES_MAX.into();
    call
}

/// Every line with `name` as a whole word.
#[must_use]
pub fn uses_call(task: &str, name: &str) -> Call {
    regex_call(task, &format!("(^|[^A-Za-z0-9_]){name}([^A-Za-z0-9_]|$)"))
}

/// The definitions worth going to from a click at `path`:`line`: not the clicked line itself.
#[must_use]
pub fn definitions(found: Vec<Place>, path: &str, line: u32) -> Vec<Place> {
    found
        .into_iter()
        .filter(|p| p.path != path || p.line != line)
        .collect()
}

/// Of the variables found in a file, the one defined closest above `line`.
#[must_use]
pub fn closest_above(found: Vec<Place>, line: u32) -> Option<Place> {
    found
        .into_iter()
        .filter(|p| p.line < line)
        .max_by_key(|p| p.line)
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
    fn the_clicked_definition_is_nowhere_to_go() {
        let only = [place("c.rs", 1, "pub fn send() {")];
        assert_eq!(definitions(only.to_vec(), "a.rs", 1), only);
        assert!(definitions(only.to_vec(), "c.rs", 1).is_empty());
    }

    #[test]
    fn a_variable_is_the_one_just_above() {
        let found = || {
            vec![
                place("a.rs", 3, "    let mut send = 1;"),
                place("a.rs", 9, "    let send = 2;"),
                place("a.rs", 30, "    let send = 3;"),
            ]
        };
        assert_eq!(closest_above(found(), 12), Some(found().remove(1)));
        assert_eq!(closest_above(found(), 3), None);
    }

    /// A name like `data` is a variable in more places than one search lists.
    #[test]
    fn variables_are_asked_for_in_their_own_file_only() {
        let everywhere = definition_call("t", "data").params;
        assert!(everywhere.get("prefix").is_none());
        assert!(!everywhere["query"].as_str().unwrap().contains("let"));
        let here = variable_call("t", "data", "a.rs").params;
        assert_eq!(here["prefix"], "a.rs");
        assert!(here["query"].as_str().unwrap().contains("(let|var|val)"));
    }
}
