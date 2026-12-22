//! File paths in a chat message become links (Luke 12/22): `src/foo.rs:81` in backticks or in the
//! sentence gets the path itself as its Markdown destination, which `ui::paths::from_uri` reads
//! back on a click. Works on the message's Markdown source, one line at a time.

use std::fmt::Write as _;
use std::ops::Range;

use crate::ui::paths;

/// Where on a line paths may become links.
#[derive(Debug)]
pub struct Line {
    /// Links and images already there, `[text](destination)`, and plain addresses.
    taken: Vec<Range<usize>>,
    /// False in what may be an indented code block, or a code span open across lines.
    linkable: bool,
}

impl Line {
    #[must_use]
    pub fn new(line: &str) -> Self {
        // An address may hold brackets and `=`, which end a path: `https://a.b/x?f=c/d.html`.
        let addresses = line.match_indices("://").map(|(at, _)| {
            let start = line[..at]
                .char_indices()
                .rfind(|(_, c)| c.is_whitespace())
                .map_or(0, |(i, _)| i);
            let end = line[at..]
                .find(char::is_whitespace)
                .map_or(line.len(), |e| at + e);
            start..end
        });
        let taken = line
            .match_indices("](")
            .map(|(at, _)| {
                let start = line[..at].rfind('[').unwrap_or(at);
                let end = line[at..].find(')').map_or(line.len(), |e| at + e + 1);
                start..end
            })
            .chain(addresses)
            .collect();
        let indented = line.starts_with("    ") || line.starts_with('\t');
        Self {
            taken,
            linkable: !indented && !open_code_span(line),
        }
    }

    fn free(&self, r: &Range<usize>) -> bool {
        self.linkable
            && self
                .taken
                .iter()
                .all(|t| t.end <= r.start || r.end <= t.start)
    }

    /// A code span as written, backticks included, starting at byte `at` of the line.
    pub fn code(&self, at: usize, span: &str, out: &mut String) {
        let inner = span.trim_matches('`').trim();
        if self.free(&(at..at + span.len())) && paths::path(inner).is_some() {
            link(span, inner, out);
        } else {
            out.push_str(span);
        }
    }

    /// Prose between code spans and tags, starting at byte `at` of the line.
    pub fn prose(&self, at: usize, text: &str, out: &mut String) {
        let chars: Vec<char> = text.chars().collect();
        let mut done = 0;
        while let Some((r, _)) = paths::next_path(&chars, done) {
            out.extend(&chars[done..r.start]);
            let shown: String = chars[r.clone()].iter().collect();
            let from = at + chars[..r.start].iter().map(|c| c.len_utf8()).sum::<usize>();
            // `[a.md]: …` defines a reference: its text is not prose.
            if self.free(&(from..from + shown.len())) && !in_brackets(&chars, &r) {
                link(&shown, &shown, out);
            } else {
                out.push_str(&shown);
            }
            done = r.end;
        }
        out.extend(&chars[done..]);
    }
}

fn in_brackets(chars: &[char], r: &Range<usize>) -> bool {
    r.start > 0 && chars[r.start - 1] == '[' && chars.get(r.end) == Some(&']')
}

fn link(shown: &str, path: &str, out: &mut String) {
    out.push('[');
    out.push_str(shown);
    out.push_str("](");
    for b in path.bytes() {
        if b.is_ascii_alphanumeric() || b"/._-:#~".contains(&b) {
            out.push(char::from(b));
        } else {
            let _ = write!(out, "%{b:02X}");
        }
    }
    out.push(')');
}

/// Whether a run of backticks on the line has no closing one.
fn open_code_span(line: &str) -> bool {
    let mut rest = line;
    while let Some(at) = rest.find('`') {
        rest = &rest[at..];
        let ticks = rest.len() - rest.trim_start_matches('`').len();
        let (run, after) = rest.split_at(ticks);
        match after.find(run) {
            Some(end) => rest = &after[end + ticks..],
            None => return true,
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::super::rich::sanitize;

    #[test]
    fn paths_in_code_and_prose_become_links() {
        assert_eq!(
            sanitize("见 `src/foo.rs:81` 和 ~/x/REPORT.md。"),
            "见 [`src/foo.rs:81`](src/foo.rs:81) 和 [~/x/REPORT.md](~/x/REPORT.md)。"
        );
        assert_eq!(
            sanitize("- **docs/设计.md**"),
            "- **[docs/设计.md](docs/%E8%AE%BE%E8%AE%A1.md)**"
        );
        assert_eq!(sanitize("| a.rs:1 | b |"), "| [a.rs:1](a.rs:1) | b |");
    }

    #[test]
    fn links_addresses_code_and_words_stay_as_written() {
        for text in [
            "[the plan](docs/a.md) and and/or",
            "[docs/a.md `b.rs`](https://a.b/c.html)",
            "![shot](/tmp/a.png)",
            "https://a.b/x/c.html and https://a.b/x_(y/c.html)",
            "[docs/a.md]: x",
            "run `cat /tmp/a.md` now",
            "    src/a.rs",
            "open ` src/a.rs",
            "```\nsrc/a.rs\n```",
        ] {
            assert_eq!(sanitize(text), text);
        }
        assert_eq!(
            sanitize("[PR](https://a.b/c) in src/a.rs"),
            "[PR](https://a.b/c) in [src/a.rs](src/a.rs)"
        );
    }
}
