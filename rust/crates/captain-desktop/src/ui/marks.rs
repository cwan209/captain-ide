//! The two Markdown marks agents put in one-line and short texts, for places too small for a full
//! Markdown view: `code` and `- ` bullets. Everything else stays as written.

use std::ops::Range;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
use gpui_kit::{App, HighlightStyle, StyledText};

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

/// `text` without its marks, and where its code is.
#[must_use]
pub fn marked(text: &str) -> (String, Vec<Range<usize>>) {
    let mut out = String::with_capacity(text.len());
    let mut code = Vec::new();
    for (n, line) in text.lines().enumerate() {
        if n > 0 {
            out.push('\n');
        }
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
}
