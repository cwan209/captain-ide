//! What the terminal of the Codex CLI shows (0.180.0). As for Claude's, every check leans towards
//! "no": text typed into a dialog could answer it.

use crate::types::ScreenProbe;

/// Marks the input box, and the chosen line of a dialog.
const PROMPT: &str = "› ";

/// The first screen of a Codex that nobody signed in to.
const SIGN_IN: [&str; 2] = ["Welcome to Codex", "Sign in with ChatGPT"];

fn is_rule(line: Option<&String>) -> bool {
    line.is_some_and(|l| {
        let t = l.trim();
        t.chars().count() >= 10 && t.chars().all(|c| c == '─')
    })
}

/// The cursor stands first in the input box, which alone has a rule right above and right below.
/// What follows it is a hint.
#[must_use]
pub fn is_at_input_prompt(screen: &ScreenProbe) -> bool {
    let row = screen.cursor.row;
    let line = screen.lines.get(row);
    row > 0
        && screen.cursor.col == PROMPT.chars().count()
        && line.is_some_and(|l| l.starts_with(PROMPT))
        && is_rule(screen.lines.get(row - 1))
        && is_rule(screen.lines.get(row + 1))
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
        assert!(is_at_input_prompt(&probe(&[RULE, hint, RULE], 1, 2)));
        assert!(!is_at_input_prompt(&probe(&[RULE, "› fix it", RULE], 1, 8)));
        // A dialog marks its choice the same way, and an earlier message its start.
        for around in [
            ["Trust this folder?", "› 1. Yes", "  2. No"],
            ["", hint, ""],
        ] {
            assert!(!is_at_input_prompt(&probe(&around, 1, 2)));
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
