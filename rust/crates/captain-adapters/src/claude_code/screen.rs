//! Screen reading for the pty fallback. Wrong answers are asymmetric: a false "at prompt" can type
//! into a permission or trust dialog and approve something, a false "not at prompt" only raises an
//! ask. So every check leans towards "no".

use std::sync::LazyLock;

use regex::Regex;

use crate::types::ScreenProbe;

/// Text that means a dialog or selector is open, whatever else the screen shows.
static DIALOG: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"(?i)do you want to",
        r"(?i)trust (the files in )?this folder",
        r"(?i)\bno, exit\b",
        r"(?im)^\s*[❯>]?\s*\d\.\s+(yes|no)\b",
        r"(?i)esc to cancel",
        r"(?i)enter to (confirm|select)",
    ]
    .iter()
    .filter_map(|p| Regex::new(p).ok())
    .collect()
});

static TRUST: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)trust (the files in )?this folder").ok());

/// The prompt marker, optionally inside a box border, with nothing typed before the cursor.
static EMPTY_PROMPT: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^\s*[│|]?\s*[>❯]\s?$").ok());

#[must_use]
pub fn has_dialog(screen: &ScreenProbe) -> bool {
    let text = screen.lines.join("\n");
    // A pattern that failed to compile counts as a dialog: lean towards "no".
    DIALOG.len() < 6 || DIALOG.iter().any(|re| re.is_match(&text))
}

#[must_use]
pub fn is_trust_dialog(screen: &ScreenProbe) -> bool {
    TRUST
        .as_ref()
        .is_some_and(|re| re.is_match(&screen.lines.join("\n")))
}

/// At an empty input prompt: the cursor's line holds only the prompt marker before the cursor
/// (placeholder hints after it are fine) and no dialog is on screen.
#[must_use]
pub fn is_at_input_prompt(screen: &ScreenProbe) -> bool {
    if has_dialog(screen) {
        return false;
    }
    let Some(line) = screen.lines.get(screen.cursor.row) else {
        return false;
    };
    let before = crate::text::js_prefix(line, screen.cursor.col);
    EMPTY_PROMPT.as_ref().is_some_and(|re| re.is_match(before))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Cursor;

    fn probe(lines: &[&str], row: usize, col: usize) -> ScreenProbe {
        ScreenProbe {
            lines: lines.iter().map(|s| (*s).to_owned()).collect(),
            cursor: Cursor { row, col },
            cols: 80,
            rows: 24,
        }
    }

    #[test]
    fn prompt_and_dialogs() {
        assert!(is_at_input_prompt(&probe(&["", "│ > Try \"x\""], 1, 4)));
        assert!(!is_at_input_prompt(&probe(&["│ > hello"], 0, 9)));
        assert!(!is_at_input_prompt(&probe(
            &["Do you want to proceed?", "❯ 1. Yes", "> "],
            2,
            2
        )));
        assert!(is_trust_dialog(&probe(
            &["Do you trust the files in this folder?"],
            0,
            0
        )));
    }
}
