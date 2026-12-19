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

/// `lead` then `text`, cut into rows of `width` cells (any grapheme may end a row), and the
/// cursor's `(row, col)`: a long input wraps instead of scrolling its start out of sight (#307).
#[must_use]
pub fn rows(
    lead: &str,
    text: &str,
    cur: usize,
    width: usize,
) -> (Vec<String>, Vec<usize>, (usize, usize)) {
    let width = width.max(2);
    let cur = cur.min(text.len());
    let mut rows = vec![String::new()];
    let mut lead_cells = vec![0usize];
    let mut col = 0usize;
    let mut at = (0, 0);
    let put = |g: &str,
               rows: &mut Vec<String>,
               lead_cells: &mut Vec<usize>,
               col: &mut usize,
               is_lead: bool| {
        let w = grapheme_width(g);
        if *col + w > width {
            rows.push(String::new());
            lead_cells.push(0);
            *col = 0;
        }
        if let Some(r) = rows.last_mut() {
            r.push_str(g);
        }
        if is_lead && let Some(l) = lead_cells.last_mut() {
            *l += w;
        }
        *col += w;
    };
    for g in lead.graphemes(true) {
        put(g, &mut rows, &mut lead_cells, &mut col, true);
    }
    for (i, g) in text.grapheme_indices(true) {
        if i == cur {
            at = if col >= width {
                (rows.len(), 0)
            } else {
                (rows.len() - 1, col)
            };
        }
        put(g, &mut rows, &mut lead_cells, &mut col, false);
    }
    if cur >= text.len() {
        at = if col >= width {
            (rows.len(), 0)
        } else {
            (rows.len() - 1, col)
        };
        if at.0 == rows.len() {
            rows.push(String::new());
            lead_cells.push(0);
        }
    }
    (rows, lead_cells, at)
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
    fn a_long_input_wraps_and_keeps_its_start() {
        let text = "请改树：文档和示例不用等实现做完";
        let (r, lead, at) = rows("评论：", text, text.len(), 20);
        assert!(r[0].starts_with("评论：请改树"), "{r:?}");
        assert_eq!(lead[0], 6);
        assert_eq!(r.concat(), format!("评论：{text}"));
        assert_eq!(
            at,
            (
                r.len() - 1,
                r.last()
                    .map_or(0, |l| crate::panel::task::markdown::text_width(l))
            )
        );
    }

    #[test]
    fn the_view_follows_the_cursor() {
        let t = "abcdefghij";
        assert_eq!(view(t, t.len(), 5), ("ghij".to_owned(), 4));
        assert_eq!(view(t, 0, 5), ("abcd".to_owned(), 0));
        assert_eq!(view("中文", 3, 10), ("中文".to_owned(), 2));
    }
}
