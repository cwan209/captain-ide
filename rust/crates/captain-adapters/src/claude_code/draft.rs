//! Text the person typed into Claude's input box and did not send (measured 12/22, Claude Code
//! 2.1.355). Ctrl-S sets it aside: the box empties, "draft stashed" shows right above it, and the
//! next message sent brings the text back by itself, also mid-turn and for several lines or a long
//! paste. Three things to know:
//!
//! - Only one text fits: a second Ctrl-S with other text in the box replaces the first for good.
//! - A `/…` or `!…` text is not brought back by itself: Ctrl-S in the empty box does that.
//! - The hint keeps its place in a window 45 columns wide.

use super::screen::{dialog_in, is_at_input_prompt, is_rule};
use crate::types::ScreenProbe;

const STASH: &str = "\u{13}";
const STASHED: &str = "draft stashed";

/// The rows of the box's rules: the last one above the cursor and the first one below it.
fn box_rules(s: &ScreenProbe) -> Option<(usize, usize)> {
    let row = s.cursor.row;
    let top = s.lines.get(..row)?.iter().rposition(|l| is_rule(l))?;
    let below = s.lines.get(row + 1..)?.iter().position(|l| is_rule(l))?;
    Some((top, row + 1 + below))
}

fn stashed(s: &ScreenProbe, top: usize) -> bool {
    top.checked_sub(1)
        .and_then(|r| s.lines.get(r))
        .is_some_and(|l| l.contains(STASHED))
}

/// `None` also when a text is set aside already: it would be lost.
pub(super) fn aside_keys(s: &ScreenProbe) -> Option<&'static str> {
    if is_at_input_prompt(s) {
        return None;
    }
    let (top, _) = box_rules(s)?;
    let in_box = s
        .lines
        .get(top + 1)
        .is_some_and(|l| l.starts_with(['>', '❯', '!']));
    (in_box && !stashed(s, top) && !dialog_in(s.lines.get(top..)?)).then_some(STASH)
}

pub(super) fn back_keys(s: &ScreenProbe) -> Option<&'static str> {
    let (top, _) = box_rules(s)?;
    (is_at_input_prompt(s) && stashed(s, top)).then_some(STASH)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Cursor;

    fn screen(hint: &str, typed: &[&str], row: usize, col: usize) -> ScreenProbe {
        let rule = "─".repeat(45);
        let mut lines = vec!["● ok".to_owned(), hint.to_owned(), rule.clone()];
        lines.extend(typed.iter().map(|l| (*l).to_owned()));
        lines.extend([rule, "  ⏵⏵ auto mode on".to_owned()]);
        ScreenProbe {
            lines,
            cursor: Cursor { row: 3 + row, col },
            cols: 45,
            rows: 24,
        }
    }

    #[test]
    fn unsent_text_is_set_aside_wherever_the_cursor_is_in_it() {
        for s in [
            screen("", &["❯ half a thought"], 0, 16),
            screen("", &["❯ line a", "  line b", "  line c"], 1, 4),
            screen("", &["! ls -la"], 0, 8),
            screen("  ❯ /clear   Start a new session", &["❯ /cle"], 0, 6),
        ] {
            assert_eq!(aside_keys(&s), Some(STASH), "{:?}", s.lines);
            assert_eq!(back_keys(&s), None);
        }
    }

    #[test]
    fn an_empty_box_and_a_text_already_set_aside_are_left_alone() {
        assert_eq!(aside_keys(&screen("", &["❯ "], 0, 2)), None);
        assert_eq!(back_keys(&screen("", &["❯ "], 0, 2)), None);
        let hint = "ctrl+y to paste deleted … · draft stashed";
        assert_eq!(aside_keys(&screen(hint, &["❯ second"], 0, 8)), None);
        assert_eq!(back_keys(&screen(hint, &["❯ "], 0, 2)), Some(STASH));
    }

    #[test]
    fn no_key_is_pressed_in_a_dialog() {
        let dialog = [
            "  Bash command",
            "  Do you want to proceed?",
            "❯ 1. Yes",
            "  2. No",
        ];
        assert_eq!(aside_keys(&screen("", &dialog, 2, 2)), None);
        let picker = ["❯ 1. Opus", "  2. Haiku", "  enter to save · esc to cancel"];
        assert_eq!(aside_keys(&screen("", &picker, 0, 1)), None);
        let mut unboxed = screen("", &["❯ text"], 0, 6);
        unboxed.lines.truncate(4);
        assert_eq!(aside_keys(&unboxed), None);
    }
}
