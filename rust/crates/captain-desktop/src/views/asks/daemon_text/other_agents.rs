//! The daemon writes the cards about an agent that failed alike for Claude, Codex and Gemini, with
//! its name in them. They are read here as Claude's, and shown with the name of the one it was.

use super::{Said, runs, standing};
use crate::t;

const NAMES: [&str; 2] = ["Codex", "Gemini"];
/// Each after the name.
const LEADS: [&str; 3] = [
    " cannot use the model \"",
    " stopped with an error on \"",
    " ended right after it started ",
];
const LAST_WORDS: &str = "\nIts last words: ";
/// Stands for the program's own words, which stay as they are, while the names change.
const HOLE: &str = "\u{fffc}";

pub(super) fn other_agents(b: &str) -> Option<Said> {
    let name = NAMES.into_iter().find(|n| {
        b.strip_prefix(n)
            .is_some_and(|rest| LEADS.iter().any(|l| rest.starts_with(l)))
    })?;
    let says = format!("\n{name} says: ");
    let (ours, words, rest) = [says.as_str(), LAST_WORDS]
        .into_iter()
        .find_map(|w| {
            let at = b.find(w)? + w.len();
            // What the program says goes on to the end; the last words of one are one line.
            let end = if w == LAST_WORDS {
                b[at..].find('\n').map_or(b.len(), |n| at + n)
            } else {
                b.len()
            };
            Some((&b[..at], &b[at..end], &b[end..]))
        })
        .unwrap_or((b, "", ""));
    let hole = if words.is_empty() { "" } else { HOLE };
    let as_claude = format!("{ours}{hole}{rest}").replace(name, "Claude");
    let said = standing::standing(&as_claude).or_else(|| runs::runs(&as_claude))?;
    Some(Said {
        label: if said.label == t!("Claude 打不开", "Claude won't start") {
            if name == "Gemini" {
                t!("Gemini 打不开", "Gemini won't start")
            } else {
                t!("Codex 打不开", "Codex won't start")
            }
        } else {
            said.label
        },
        text: said.text.replace("Claude", name).replace(HOLE, words),
        next: said.next,
    })
}

#[cfg(test)]
#[path = "other_agents_tests.rs"]
mod tests;
