//! The daemon writes the cards about an agent that failed alike for Claude and Codex, with its name
//! in them. They are read here as Claude's, and shown with the name of the one it was.

use super::{Said, runs, standing};
use crate::t;

const LEADS: [&str; 3] = [
    "Codex cannot use the model \"",
    "Codex stopped with an error on \"",
    "Codex ended right after it started ",
];
/// What the program itself said comes after one of these, and stays as it is.
const ITS_WORDS: [&str; 2] = ["\nCodex says: ", "\nIts last words: "];
/// Stands for those words while the names change.
const HOLE: &str = "\u{fffc}";

pub(super) fn codex(b: &str) -> Option<Said> {
    if !LEADS.iter().any(|l| b.starts_with(l)) {
        return None;
    }
    let (ours, words, rest) = ITS_WORDS
        .iter()
        .find_map(|w| {
            let at = b.find(w)? + w.len();
            // Codex's answer goes on to the end; the last words of a program are one line.
            let end = if w.contains("last words") {
                b[at..].find('\n').map_or(b.len(), |n| at + n)
            } else {
                b.len()
            };
            Some((&b[..at], &b[at..end], &b[end..]))
        })
        .unwrap_or((b, "", ""));
    let hole = if words.is_empty() { "" } else { HOLE };
    let as_claude = format!("{ours}{hole}{rest}").replace("Codex", "Claude");
    let said = standing::standing(&as_claude).or_else(|| runs::runs(&as_claude))?;
    Some(Said {
        label: if said.label == t!("Claude 打不开", "Claude won't start") {
            t!("Codex 打不开", "Codex won't start")
        } else {
            said.label
        },
        text: said.text.replace("Claude", "Codex").replace(HOLE, words),
        next: said.next,
    })
}

#[cfg(test)]
#[path = "codex_tests.rs"]
mod tests;
