//! What the terminal of the Antigravity CLI shows (1.6.4). As for Claude's, every check leans
//! towards "no": text typed into a dialog could answer it.

use crate::types::ScreenProbe;

const PROMPT: &str = ">";
const PROMPT_COL: usize = 2;
/// What stands in the empty box: a run starts in the first mode, and the person can switch it.
const HINTS: [&str; 2] = [
    "> Accept-edits mode: file edits auto-approved",
    "> Auto mode: edits & safe commands auto-approved",
];

/// Esc runs no hook: these words are all that says it.
const STOPPED: &str = "Interrupted · What should Antigravity CLI do instead?";

/// Questions of a first start, and what the person is told of them.
const FIRST: [(&str, &str); 3] = [
    (
        "Select login method:",
        "Antigravity CLI is not signed in: sign in with Google, or set a Gemini API key",
    ),
    (
        "Choose your color scheme:",
        "Antigravity CLI is new here: go through its first questions once",
    ),
    (
        "Terms of Service & Data Use",
        "Antigravity CLI asks you to read its terms",
    ),
];

fn is_rule(line: Option<&String>) -> bool {
    line.is_some_and(|l| {
        let t = l.trim();
        t.chars().count() >= 10 && t.chars().all(|c| c == '─')
    })
}

/// The cursor stands in the empty input box, between its two rules.
#[must_use]
pub fn is_at_input_prompt(screen: &ScreenProbe) -> bool {
    let row = screen.cursor.row;
    row > 0
        && screen.cursor.col == PROMPT_COL
        && screen
            .lines
            .get(row)
            .is_some_and(|l| l.trim_end() == PROMPT || HINTS.iter().any(|h| l.starts_with(h)))
        && is_rule(screen.lines.get(row - 1))
        && is_rule(screen.lines.get(row + 1))
}

/// The person stopped the turn: it is the last thing said above a free input box.
#[must_use]
pub fn is_stopped(screen: &ScreenProbe) -> bool {
    if !is_at_input_prompt(screen) {
        return false;
    }
    let above = screen.lines[..screen.cursor.row - 1].iter().rev();
    let last = above.map(|l| l.trim()).find(|l| !l.is_empty());
    last.is_some_and(|l| l.ends_with(STOPPED))
}

/// What agy asks before it takes any work, when it does.
#[must_use]
pub fn start_dialog(screen: &ScreenProbe) -> Option<&'static str> {
    let shows = |what: &str| screen.lines.iter().any(|l| l.trim().starts_with(what));
    FIRST.iter().find(|(t, _)| shows(t)).map(|(_, say)| *say)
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
        assert!(is_at_input_prompt(&probe(&[RULE, "> ", RULE], 1, 2)));
        for mode in HINTS {
            let hint = format!("{mode} (shift+tab to cycle)");
            assert!(is_at_input_prompt(&probe(&[RULE, &hint, RULE], 1, 2)));
            assert!(!is_at_input_prompt(&probe(&[RULE, &hint, RULE], 1, 40)));
        }
        assert!(!is_at_input_prompt(&probe(&[RULE, "> fix it", RULE], 1, 2)));
        assert!(!is_at_input_prompt(&probe(&["Allow?", ">", "2. No"], 1, 2)));
        assert!(!is_at_input_prompt(&probe(&[], 3, 2)));
    }

    #[test]
    fn a_stopped_turn_is_the_last_thing_said() {
        let said = format!("  ⎿  {STOPPED}");
        assert!(is_stopped(&probe(&["> go", &said, RULE, ">", RULE], 3, 2)));
        let later = [said.as_str(), "> go on", "⡿ Working", RULE, ">", RULE];
        assert!(!is_stopped(&probe(&later, 4, 2)));
    }

    #[test]
    fn a_first_start_asks_the_person() {
        let sign_in = [" Select login method:", " > 1. Continue with Google"];
        assert!(start_dialog(&probe(&sign_in, 1, 3)).is_some());
        assert!(start_dialog(&probe(&["> fix “Select login method:”"], 0, 0)).is_none());
    }
}
