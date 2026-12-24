//! File paths in a chat message become links (Luke 12/22): `src/foo.rs:81` in backticks or in the
//! sentence gets the path itself as its Markdown destination, which `ui::paths::from_uri` reads
//! back on a click. So do the tasks, pull requests and tickets `refs` knows. Works on the message's Markdown source, one line at a time.

use std::fmt::Write as _;
use std::ops::Range;

use super::refs::Known;
use crate::ui::paths;

/// Where on a line paths may become links.
#[derive(Debug)]
pub struct Line<'a> {
    known: &'a Known,
    /// Links and images already there, `[text](destination)`, and plain addresses.
    taken: Vec<Range<usize>>,
    /// False in what may be an indented code block, or a code span open across lines.
    linkable: bool,
}

impl<'a> Line<'a> {
    #[must_use]
    pub fn new(line: &str, known: &'a Known) -> Self {
        // An address may hold brackets and `=`, which end a path: `https://a.b/x?f=c/d.html`.
        let mut address = 0..0;
        let addresses = line.match_indices("://").filter_map(|(at, _)| {
            // Another one in the same address, or in a list of them without spaces.
            if address.contains(&at) {
                return None;
            }
            let start = line[..at]
                .char_indices()
                .rfind(|(_, c)| c.is_whitespace())
                .map_or(0, |(i, _)| i);
            let end = line[at..]
                .find(char::is_whitespace)
                .map_or(line.len(), |e| at + e);
            address = start..end;
            Some(start..end)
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
            known,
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
        if !self.free(&(at..at + span.len())) {
            out.push_str(span);
        } else if let Some(dest) = self.known.exact(inner) {
            link(span, &dest, out);
        } else if paths::path(inner).is_some() && self.known.is_file(inner) {
            link(span, inner, out);
        } else {
            out.push_str(span);
        }
    }

    /// Prose between code spans and tags, starting at byte `at` of the line.
    pub fn prose(&self, at: usize, text: &str, out: &mut String) {
        let chars: Vec<char> = text.chars().collect();
        let bytes = |r: Range<usize>| chars[r].iter().map(|c| c.len_utf8()).sum::<usize>();
        let (mut done, mut from) = (0, at);
        // Each is looked for again only once passed: a line may name hundreds (C23).
        let mut name = self.known.next(&chars, 0);
        let mut path = paths::next_path(&chars, 0);
        // Whichever starts first; a path is its own destination.
        while let Some((r, dest)) = match (&name, &path) {
            (Some(n), Some(p)) if p.0.start < n.0.start => Some((p.0.clone(), None)),
            (Some(n), _) => Some((n.0.clone(), Some(n.1.clone()))),
            (None, p) => p.as_ref().map(|p| (p.0.clone(), None)),
        } {
            out.extend(&chars[done..r.start]);
            let shown: String = chars[r.clone()].iter().collect();
            from += bytes(done..r.start);
            // `[a.md]: …` defines a reference: its text is not prose.
            let there = dest.is_some() || self.known.is_file(&shown);
            if there && self.free(&(from..from + shown.len())) && !in_brackets(&chars, &r) {
                link(&shown, dest.as_deref().unwrap_or(&shown), out);
            } else {
                out.push_str(&shown);
            }
            from += shown.len();
            done = r.end;
            if name.as_ref().is_some_and(|n| n.0.start < done) {
                name = self.known.next(&chars, done);
            }
            if path.as_ref().is_some_and(|p| p.0.start < done) {
                path = paths::next_path(&chars, done);
            }
        }
        out.extend(&chars[done..]);
    }
}

/// Every path in `text` that could become a link, as written there, with where it may lead.
#[cfg(any(target_os = "macos", captain_desktop_linux, test))]
#[must_use]
pub fn paths_in(text: &str) -> Vec<(String, paths::PathRef)> {
    let spans = text.split('`').map(str::trim);
    let mut found: Vec<_> = spans
        .filter_map(|s| Some((s.to_owned(), paths::path(s)?)))
        .collect();
    let chars: Vec<char> = text.chars().collect();
    let mut from = 0;
    while let Some((r, path)) = paths::next_path(&chars, from) {
        found.push((chars[r.clone()].iter().collect(), path));
        from = r.end;
    }
    found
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
    use super::super::refs::Known;
    use super::super::rich;

    #[test]
    fn only_files_that_exist_link() {
        let text = "`package.json` and src/a.rs:3, not src/b.rs or `no such.md`";
        let found: Vec<String> = super::paths_in(text).into_iter().map(|p| p.0).collect();
        for path in ["package.json", "src/a.rs:3", "src/b.rs"] {
            assert!(found.iter().any(|f| f == path), "{path}: {found:?}");
        }
        let mut known = Known::default();
        known.only_files(["src/a.rs:3".to_owned()].into());
        assert_eq!(
            rich::sanitize(text, &known),
            "`package.json` and [src/a.rs:3](src/a.rs:3), not src/b.rs or `no such.md`"
        );
    }

    fn sanitize(text: &str) -> String {
        rich::sanitize(text, &Known::default())
    }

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
            "see ![shot](/tmp/a.png)",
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
