//! One-line text inputs with a cursor (#264): ←/→, Home/End (and ^a/^e) and Delete, so a typo in
//! the middle of a title is fixed where it is instead of deleting back to it. The cursor is a
//! byte offset into the text, always on a grapheme boundary.

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use unicode_segmentation::UnicodeSegmentation;

use super::wrap::grapheme_width;

fn prev(text: &str, cur: usize) -> usize {
    text[..cur]
        .grapheme_indices(true)
        .next_back()
        .map_or(0, |(i, _)| i)
}

fn next(text: &str, cur: usize) -> usize {
    text[cur..]
        .graphemes(true)
        .next()
        .map_or(cur, |g| cur + g.len())
}

/// Puts `s` at the cursor.
pub fn insert(text: &mut String, cur: &mut usize, s: &str) {
    *cur = (*cur).min(text.len());
    text.insert_str(*cur, s);
    *cur += s.len();
}

/// Applies an editing key; `false` when `k` is not one (Enter, Esc and the like stay the caller's).
pub fn key(text: &mut String, cur: &mut usize, k: &KeyEvent) -> bool {
    *cur = (*cur).min(text.len());
    let ctrl = k.modifiers.contains(KeyModifiers::CONTROL);
    match k.code {
        KeyCode::Left => *cur = prev(text, *cur),
        KeyCode::Right => *cur = next(text, *cur),
        KeyCode::Home => *cur = 0,
        KeyCode::Char('a') if ctrl => *cur = 0,
        KeyCode::End => *cur = text.len(),
        KeyCode::Char('e') if ctrl => *cur = text.len(),
        KeyCode::Char('u') if ctrl => {
            text.clear();
            *cur = 0;
        }
        KeyCode::Backspace => {
            let p = prev(text, *cur);
            text.replace_range(p..*cur, "");
            *cur = p;
        }
        KeyCode::Delete => {
            let n = next(text, *cur);
            text.replace_range(*cur..n, "");
        }
        KeyCode::Char(c) if !ctrl => {
            let mut b = [0u8; 4];
            insert(text, cur, c.encode_utf8(&mut b));
        }
        _ => return false,
    }
    true
}

/// What fits in `w` cells, and the cursor's cell in it: the window scrolls so the cursor stays
/// in view, with the text's end showing whenever the cursor is there.
#[must_use]
pub fn view(text: &str, cur: usize, w: usize) -> (String, usize) {
    let cur = cur.min(text.len());
    let gs: Vec<(usize, &str)> = text.grapheme_indices(true).collect();
    let at = gs.iter().position(|(i, _)| *i >= cur).unwrap_or(gs.len());
    // Room for the cursor cell itself at the end.
    let room = w.saturating_sub(1).max(1);
    let mut start = at;
    let mut used = 0;
    while start > 0 && used + grapheme_width(gs[start - 1].1) <= room {
        start -= 1;
        used += grapheme_width(gs[start].1);
    }
    let mut end = at;
    let mut total = used;
    while end < gs.len() && total + grapheme_width(gs[end].1) <= room {
        total += grapheme_width(gs[end].1);
        end += 1;
    }
    let shown: String = gs[start..end].iter().map(|(_, g)| *g).collect();
    (shown, used)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn press(text: &mut String, cur: &mut usize, code: KeyCode) {
        assert!(key(text, cur, &KeyEvent::new(code, KeyModifiers::NONE)));
    }

    #[test]
    fn left_then_typing_inserts_in_the_middle() {
        let (mut t, mut c) = ("测试中文标".to_owned(), "测试中文标".len());
        press(&mut t, &mut c, KeyCode::Left);
        press(&mut t, &mut c, KeyCode::Left);
        press(&mut t, &mut c, KeyCode::Char('X'));
        assert_eq!(t, "测试中X文标");
        press(&mut t, &mut c, KeyCode::Backspace);
        press(&mut t, &mut c, KeyCode::Delete);
        assert_eq!(t, "测试中标");
        press(&mut t, &mut c, KeyCode::Home);
        press(&mut t, &mut c, KeyCode::Char('A'));
        press(&mut t, &mut c, KeyCode::End);
        press(&mut t, &mut c, KeyCode::Char('Z'));
        assert_eq!(t, "A测试中标Z");
        assert!(!key(
            &mut t,
            &mut c,
            &KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE)
        ));
    }

    #[test]
    fn the_view_follows_the_cursor() {
        let t = "abcdefghij";
        assert_eq!(view(t, t.len(), 5), ("ghij".to_owned(), 4));
        assert_eq!(view(t, 0, 5), ("abcd".to_owned(), 0));
        assert_eq!(view("中文", 3, 10), ("中文".to_owned(), 2));
    }
}
