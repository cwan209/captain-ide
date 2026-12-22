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
