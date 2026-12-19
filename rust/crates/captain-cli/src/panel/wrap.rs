//! Line wrapping for mixed Chinese and Latin text. ratatui's word wrap breaks only at spaces, so a
//! run of CJK reads as one long word and a row ends early, at the last ASCII space (#269). Here a
//! row may also break next to any wide character, as Chinese typesetting does, except before
//! closing punctuation (`。`, `，`, `）`) or after opening punctuation (`（`, `「`).

use ratatui::style::Style;
use ratatui::text::{Line, Span};
use unicode_segmentation::UnicodeSegmentation;
use unicode_width::UnicodeWidthStr;

/// Cells a grapheme takes. Control characters take none; anything else at least one, so a cursor
/// always moves.
#[must_use]
pub fn grapheme_width(g: &str) -> usize {
    if g.chars().all(char::is_control) {
        return 0;
    }
    g.width().clamp(1, 2)
}

/// One grapheme and its style.
#[derive(Debug, Clone)]
pub struct G<S> {
    pub text: String,
    pub style: S,
    pub w: usize,
}

pub fn graphemes<S: Copy>(text: &str, style: S) -> Vec<G<S>> {
    text.graphemes(true)
        .map(|g| G {
            text: g.to_owned(),
            style,
            w: grapheme_width(g),
        })
        .collect()
}

const CLOSE: &str = "。，、；：！？）」』》】〕〉”’…—·%,.;:!?)]}";
const OPEN: &str = "（「『《【〔〈“‘([{";

fn one_of(g: &str, set: &str) -> bool {
    let mut cs = g.chars();
    matches!((cs.next(), cs.next()), (Some(c), None) if set.contains(c))
}

/// May a row end between `a` and `b`? Spaces are handled apart: they are consumed by the break.
fn can_break<S>(a: &G<S>, b: &G<S>) -> bool {
    (a.w == 2 || b.w == 2)
        && a.text != " "
        && b.text != " "
        && !one_of(&b.text, CLOSE)
        && !one_of(&a.text, OPEN)
}

/// Wrap graphemes to `width` cells. The first `lead` graphemes (a bullet, a quote bar, a gutter,
/// a card border) are never a break point, and `indent` starts every later row. No row is ever
/// wider than `width`: the grid would cut a wide character in two.
pub fn wrap_graphemes<S: Copy>(
    items: Vec<G<S>>,
    width: usize,
    lead: usize,
    indent: &[G<S>],
) -> Vec<Vec<G<S>>> {
    let mut rows = Vec::new();
    let mut row: Vec<G<S>> = Vec::new();
    let mut lead_len = lead;
    let mut w = 0usize;
    let new_row = |carry: Vec<G<S>>, row: &mut Vec<G<S>>, lead_len: &mut usize, w: &mut usize| {
        *row = indent.iter().cloned().chain(carry).collect();
        *lead_len = indent.len();
        *w = row.iter().map(|x| x.w).sum();
    };
    // The last place this row may end: `(end, carry_from)`. A break this close to the row's start
    // ("- 很长的英文单词…") would leave a stub row: cut instead.
    let last_break = |row: &[G<S>], lead_len: usize| -> Option<(usize, usize)> {
        for i in (lead_len + 1..row.len()).rev() {
            let at = if row[i].text == " " {
                (i, i + 1)
            } else if can_break(&row[i - 1], &row[i]) {
                (i, i)
            } else {
                continue;
            };
            let before: usize = row[lead_len..i].iter().map(|x| x.w).sum();
            return (before * 3 >= width).then_some(at);
        }
        None
    };
    for x in items {
        if w + x.w > width && row.len() > lead_len {
            if x.text == " " {
                // The space at the edge is the break itself.
                rows.push(std::mem::take(&mut row));
                new_row(Vec::new(), &mut row, &mut lead_len, &mut w);
                continue;
            }
            let here = row.last().is_some_and(|l| can_break(l, &x));
            if here {
                rows.push(std::mem::take(&mut row));
                new_row(Vec::new(), &mut row, &mut lead_len, &mut w);
            } else if let Some((end, from)) = last_break(&row, lead_len) {
                let carry = row[from..].to_vec();
                row.truncate(end);
                rows.push(std::mem::take(&mut row));
                new_row(carry, &mut row, &mut lead_len, &mut w);
            } else {
                rows.push(std::mem::take(&mut row));
                new_row(Vec::new(), &mut row, &mut lead_len, &mut w);
            }
            // A carried word longer than the room left: cut it where it stands.
            if w + x.w > width && row.len() > lead_len {
                rows.push(std::mem::take(&mut row));
                new_row(Vec::new(), &mut row, &mut lead_len, &mut w);
            }
        }
        w += x.w;
        row.push(x);
    }
    rows.push(row);
    rows
}

fn to_line(gs: Vec<G<Style>>, line_style: Style) -> Line<'static> {
    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut cur: Option<(String, Style)> = None;
    for g in gs {
        match &mut cur {
            Some((t, s)) if *s == g.style => t.push_str(&g.text),
            _ => {
                if let Some((t, s)) = cur.take() {
                    spans.push(Span::styled(t, s));
                }
                cur = Some((g.text, g.style));
            }
        }
    }
    if let Some((t, s)) = cur {
        spans.push(Span::styled(t, s));
    }
    Line::from(spans).style(line_style)
}

/// `line` as rows of at most `width` cells. Its first `lead` graphemes stay on the first row and
/// `indent` (styled like the line's first span) starts every later row: a card's `│ ` border
/// then runs down the whole paragraph.
#[must_use]
pub fn wrap_line(line: &Line<'_>, width: usize, lead: usize, indent: &str) -> Vec<Line<'static>> {
    let width = width.max(1);
    let items: Vec<G<Style>> = line
        .spans
        .iter()
        .flat_map(|s| graphemes(&s.content, s.style))
        .collect();
    let indent_style = line.spans.first().map_or_else(Style::default, |s| s.style);
    let indent = graphemes(indent, indent_style);
    wrap_graphemes(items, width, lead, &indent)
        .into_iter()
        .map(|r| to_line(r, line.style))
        .collect()
}

/// Every line wrapped to `width`, for a `Paragraph` without ratatui's word wrap.
#[must_use]
pub fn wrap_lines(lines: &[Line<'_>], width: usize) -> Vec<Line<'static>> {
    lines
        .iter()
        .flat_map(|l| wrap_line(l, width, 0, ""))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rows(text: &str, width: usize) -> Vec<String> {
        wrap_line(&Line::raw(text), width, 0, "")
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect()
    }

    #[test]
    fn breaks_between_chinese_characters_not_at_the_last_space() {
        let r = rows("删除仓库里的 OLD_NOTES.txt。规则：删之前必须先用 git", 36);
        // Before, the first row stopped at 「的」 and left 23 cells empty.
        assert_eq!(r[0], "删除仓库里的 OLD_NOTES.txt。规则：删");
        assert!(r.iter().all(|x| x.width() <= 36), "{r:?}");
        // A Latin word is still never split while a space can take the break.
        assert_eq!(
            rows("删除仓库里的 OLD_NOTES.txt", 20),
            vec!["删除仓库里的", "OLD_NOTES.txt"]
        );
        let r = rows(
            "说明情况后结束，不要改别的东西。如果被拒绝，就用 capi ask 说明",
            16,
        );
        assert!(
            r.iter()
                .all(|x| x.width() >= 12 || x == r.last().unwrap_or(x)),
            "{r:?}"
        );
    }

    #[test]
    fn never_starts_a_row_with_closing_punctuation() {
        let r = rows("一二三四五六七八九。十", 18);
        assert_eq!(r, vec!["一二三四五六七八", "九。十"]);
    }

    #[test]
    fn latin_words_still_break_at_spaces() {
        assert_eq!(
            rows("hello brave new world", 12),
            vec!["hello brave", "new world"]
        );
    }

    #[test]
    fn indent_carries_a_border_down_the_paragraph() {
        let r = wrap_line(
            &Line::raw("│ 写文件 /Users/x/notes/a.md 在工作区外"),
            14,
            2,
            "│ ",
        );
        let t: Vec<String> = r
            .iter()
            .map(|l| l.spans.iter().map(|s| s.content.as_ref()).collect())
            .collect();
        assert!(
            t.len() > 1 && t.iter().all(|x| x.starts_with("│ ")),
            "{t:?}"
        );
        assert!(t.iter().all(|x| x.width() <= 14), "{t:?}");
    }
}
