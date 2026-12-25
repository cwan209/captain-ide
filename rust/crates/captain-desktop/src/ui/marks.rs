//! The Markdown marks agents put in short texts, for places too small for a full Markdown view:
//! `code`, fenced code and `- ` bullets. Everything else stays as written.

use std::ops::Range;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
use gpui_kit::{App, FontWeight, HighlightStyle, StyledText};

/// The `code` spans of one line, ticks included. An odd tick is only a tick.
#[must_use]
pub fn code_spans(line: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(open) = line[at..].find('`').map(|i| at + i) {
        let Some(close) = line[open + 1..].find('`').map(|i| open + 1 + i) else {
            break;
        };
        // An empty pair is part of a fence.
        if close > open + 1 {
            out.push(open..close + 1);
        }
        at = close + 1;
    }
    out
}

/// Where the underscores of names like `__main__.py` are: Markdown would drop them and turn the
/// name bold (Mac mini 12/22). Bold is written with stars; code and addresses are left alone.
#[must_use]
pub fn name_marks(line: &str) -> Vec<usize> {
    let mut out = Vec::new();
    if !line.contains("__") {
        return out;
    }
    let code = code_spans(line);
    let b = line.as_bytes();
    let word = |at: usize| {
        b.get(at)
            .is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'_')
    };
    let mut at = 0;
    // Kept on the way: read back from every word, a long line took minutes (C23).
    let mut in_address = false;
    while at < b.len() {
        if !word(at) {
            // None inside a character.
            if let Some(c) = line.get(at..).and_then(|rest| rest.chars().next()) {
                in_address = !c.is_whitespace() && (in_address || line[at..].starts_with("://"));
            }
            at += 1;
            continue;
        }
        let end = (at..b.len()).find(|i| !word(*i)).unwrap_or(b.len());
        let w = &line[at..end];
        if w.len() > 4
            && w.starts_with("__")
            && w.ends_with("__")
            && !in_address
            && !code.iter().any(|c| c.contains(&at))
        {
            out.extend([at, at + 1, end - 2, end - 1]);
        }
        at = end;
    }
    out
}

/// `line` with [`name_marks`] escaped.
#[must_use]
pub fn keep_names(line: &str) -> String {
    let marks = name_marks(line);
    let mut out = String::with_capacity(line.len() + marks.len());
    let mut from = 0;
    for at in marks {
        out.push_str(&line[from..at]);
        out.push('\\');
        from = at;
    }
    out.push_str(&line[from..]);
    out
}

/// The lines of each fenced block, from its opening fence to its closing one. One without a closing
/// fence, as in a text that was cut, is none.
fn fences(lines: &[&str]) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut open = None;
    for (n, line) in lines.iter().enumerate() {
        let line = line.trim();
        match open {
            None if line.starts_with("```") => open = Some(n),
            Some(from) if line == "```" => {
                out.push(from..n);
                open = None;
            }
            _ => {}
        }
    }
    out
}

/// `text` without its marks, and where its code is.
#[must_use]
pub fn marked(text: &str) -> (String, Vec<Range<usize>>) {
    let mut out = String::with_capacity(text.len());
    let mut code = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut fences = fences(&lines).into_iter().peekable();
    let mut n = 0;
    while let Some(line) = lines.get(n) {
        if n > 0 {
            out.push('\n');
        }
        if let Some(fence) = fences.next_if(|f| f.start == n) {
            let start = out.len();
            out.push_str(&lines[fence.start + 1..fence.end].join("\n"));
            if start < out.len() {
                code.push(start..out.len());
            }
            n = fence.end + 1;
            continue;
        }
        n += 1;
        let body = line.trim_start();
        let line = if let Some(rest) = body.strip_prefix("- ") {
            out.push_str(&line[..line.len() - body.len()]);
            out.push_str("• ");
            rest
        } else {
            line
        };
        let mut at = 0;
        for span in code_spans(line) {
            out.push_str(&line[at..span.start]);
            let start = out.len();
            out.push_str(&line[span.start + 1..span.end - 1]);
            code.push(start..out.len());
            at = span.end;
        }
        out.push_str(&line[at..]);
    }
    (out, code)
}

/// `text` with its code on a tint instead of between ticks.
#[cfg(any(target_os = "macos", captain_desktop_linux))]
#[must_use]
pub fn styled(text: &str, cx: &App) -> StyledText {
    let (text, code) = marked(text);
    let tint = HighlightStyle {
        background_color: Some(super::tone::Tone::Muted.hsla(cx).opacity(0.18)),
        ..HighlightStyle::default()
    };
    StyledText::new(text).with_highlights(code.into_iter().map(|r| (r, tint)))
}

/// A place in a text that looks different.
#[cfg(any(target_os = "macos", captain_desktop_linux, test))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    Code,
    Bold,
}

/// [`marked`], and `**bold**` without its stars. Those of a path (`src/**/x`) stay.
#[cfg(any(target_os = "macos", captain_desktop_linux, test))]
fn marked_bold(text: &str) -> (String, Vec<(Range<usize>, Look)>) {
    let (text, code) = marked(text);
    let b = text.as_bytes();
    let part_of_a_word =
        |c: Option<&u8>| c.is_some_and(|c| c.is_ascii_alphanumeric() || *c == b'/');
    let space = |c: Option<&u8>| c.is_none_or(u8::is_ascii_whitespace);
    let mut pairs: Vec<(usize, usize)> = Vec::new();
    let mut open: Option<usize> = None;
    for (at, _) in text.match_indices("**") {
        if code.iter().any(|c| c.contains(&at)) {
            continue;
        }
        let before = at.checked_sub(1).and_then(|i| b.get(i));
        let after = b.get(at + 2);
        match open.filter(|from| !text[*from..at].contains('\n')) {
            Some(from) if !space(before) && !part_of_a_word(after) && at > from + 2 => {
                pairs.push((from, at));
                open = None;
            }
            _ => open = (!space(after) && !part_of_a_word(before)).then_some(at),
        }
    }
    let stars: Vec<usize> = pairs.iter().flat_map(|(a, z)| [*a, *z]).collect();
    let mut out = String::with_capacity(text.len());
    let mut from = 0;
    for at in &stars {
        out.push_str(&text[from..*at]);
        from = at + 2;
    }
    out.push_str(&text[from..]);
    let moved = |at: usize| at - 2 * stars.iter().filter(|s| **s < at).count();
    let mut looks: Vec<_> = (code.iter())
        .map(|c| (moved(c.start)..moved(c.end), Look::Code))
        .collect();
    // Highlights may not overlap: code inside bold words keeps its own look.
    for (open, close) in pairs {
        let mut at = open + 2;
        for c in code.iter().filter(|c| open < c.start && c.end <= close) {
            looks.push((moved(at)..moved(c.start), Look::Bold));
            at = c.end;
        }
        looks.push((moved(at)..moved(close), Look::Bold));
    }
    looks.retain(|(r, _)| !r.is_empty());
    looks.sort_by_key(|(r, _)| r.start);
    (out, looks)
}

/// What an agent wrote between its commands: [`styled`], and its bold words are bold.
#[cfg(any(target_os = "macos", captain_desktop_linux))]
#[must_use]
pub fn prose(text: &str, cx: &App) -> StyledText {
    let (text, looks) = marked_bold(text);
    let tint = super::tone::Tone::Muted.hsla(cx).opacity(0.18);
    let style = |look| match look {
        Look::Code => HighlightStyle {
            background_color: Some(tint),
            ..HighlightStyle::default()
        },
        Look::Bold => HighlightStyle {
            font_weight: Some(FontWeight::BOLD),
            ..HighlightStyle::default()
        },
    };
    StyledText::new(text).with_highlights(looks.into_iter().map(|(r, look)| (r, style(look))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_and_dashes_become_code_and_bullets() {
        let (text, code) = marked("删掉 `old-logs`\n- `a` 和 b\n  - 5 - 3 `odd");
        assert_eq!(text, "删掉 old-logs\n• a 和 b\n  • 5 - 3 `odd");
        let spans: Vec<&str> = code.into_iter().map(|r| &text[r]).collect();
        assert_eq!(spans, ["old-logs", "a"]);
        assert_eq!(marked("```\nx").0, "```\nx");
    }

    #[test]
    fn fenced_code_loses_its_fences_and_is_shown_as_written() {
        let (text, code) = marked("改了 `a`：\n```sql\nSELECT `x`\n- 1\n```\n好\n```\n```\n```odd");
        assert_eq!(text, "改了 a：\nSELECT `x`\n- 1\n好\n\n```odd");
        let spans: Vec<&str> = code.into_iter().map(|r| &text[r]).collect();
        assert_eq!(spans, ["a", "SELECT `x`\n- 1"]);
    }

    #[test]
    fn bold_words_lose_their_stars_and_paths_keep_theirs() {
        let shown = |s: &str| {
            let (text, looks) = marked_bold(s);
            let of = |want| {
                let mine = looks.iter().filter(|(_, l)| *l == want);
                mine.map(|(r, _)| text[r.clone()].to_owned())
                    .collect::<Vec<_>>()
            };
            (text.clone(), of(Look::Bold), of(Look::Code))
        };
        let (text, bold, code) = shown("- **结果：**过 `a` **run `make` twice** `b`");
        assert_eq!(text, "• 结果：过 a run make twice b");
        assert_eq!(bold, ["结果：", "run ", " twice"]);
        assert_eq!(code, ["a", "make", "b"]);
        for same in [
            "src/**/a and test/**/b",
            "2 ** 3 ** 4",
            "**odd",
            "**a\nb**",
            "****",
        ] {
            assert_eq!(shown(same).0, same);
        }
    }
}
