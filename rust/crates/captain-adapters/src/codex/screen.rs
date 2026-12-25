//! What the terminal of the Codex CLI shows (0.180.0). As for Claude's, every check leans towards
//! "no": text typed into a dialog could answer it.

use crate::types::ScreenProbe;

/// Marks the input box, and the chosen line of a dialog.
const PROMPT: &str = "› ";

/// The first screen of a Codex that nobody signed in to.
const SIGN_IN: [&str; 2] = ["Welcome to Codex", "Sign in with ChatGPT"];

/// The input box ends in a rule, or in an empty line of its own colour where Codex knows the
/// terminal's.
fn is_edge(line: Option<&String>) -> bool {
    line.is_some_and(|l| {
        let t = l.trim();
        t.is_empty() || (t.chars().count() >= 10 && t.chars().all(|c| c == '─'))
    })
}

/// `1. Yes`: the chosen line of a dialog.
fn is_choice(text: &str) -> bool {
    let rest = text.trim_start_matches(|c: char| c.is_ascii_digit());
    rest.len() < text.len() && rest.starts_with('.')
}

/// The cursor stands first in the input box. What follows it is a hint.
#[must_use]
pub fn is_at_input_prompt(screen: &ScreenProbe) -> bool {
    let row = screen.cursor.row;
    let line = screen.lines.get(row);
    row > 0
        && screen.cursor.col == PROMPT.chars().count()
        && line
            .and_then(|l| l.strip_prefix(PROMPT))
            .is_some_and(|l| !is_choice(l))
        && is_edge(screen.lines.get(row - 1))
        && is_edge(screen.lines.get(row + 1))
}

/// What Codex asks before it takes any work, when it does.
#[must_use]
pub fn start_dialog(screen: &ScreenProbe) -> Option<&'static str> {
    SIGN_IN
        .iter()
        .all(|t| screen.lines.iter().any(|l| l.contains(t)))
        .then_some("Codex is not signed in: choose how to sign in")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Cursor;

    const RULE: &str = "────────────────────────";

    fn probe(lines: &[&str], row: usize, col: usize) -> ScreenProbe {
        ScreenProbe {
            lines: lines.iter().map(|s| (*s).to_owned()).collect(),
            cursor: Cursor { row, col },
            cols: 80,
            rows: 24,
        }
    }

    #[test]
    fn only_an_empty_input_box_takes_text() {
        let hint = "› Ask Codex to do anything";
        for edge in [RULE, ""] {
            assert!(is_at_input_prompt(&probe(&[edge, hint, edge], 1, 2)));
        }
        assert!(!is_at_input_prompt(&probe(&[RULE, "› fix it", RULE], 1, 8)));
        // A dialog marks its choice the same way.
        for dialog in [
            ["Trust this folder?", "› 1. Yes", "  2. No"],
            ["", "› 1. Yes", ""],
        ] {
            assert!(!is_at_input_prompt(&probe(&dialog, 1, 2)));
        }
        assert!(!is_at_input_prompt(&probe(&[], 3, 2)));
    }

    #[test]
    fn a_codex_without_a_sign_in_says_so() {
        let first = ["  Welcome to Codex, OpenAI's", "> 1. Sign in with ChatGPT"];
        assert!(start_dialog(&probe(&first, 1, 0)).is_some());
        assert!(start_dialog(&probe(&["› Sign in with ChatGPT is broken"], 0, 0)).is_none());
    }
}
