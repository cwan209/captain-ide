//! OSC 8 hyperlinks (Claude Code prints file paths and URLs with them) and OSC 52 clipboard
//! writes. Platform-free: which link is under a cell, and which links may be opened.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::search::Match;
use captain_mux::screen::Screen;

/// The link under a cell of the visible screen: its URI and the cells it covers on that row.
#[must_use]
pub fn link_at(screen: &Screen, col: u16, row: u16) -> Option<(String, Match)> {
    let term = screen.term();
    let grid = term.grid();
    let off = i32::try_from(grid.display_offset()).ok()?;
    let line = Line(i32::from(row) - off);
    if usize::from(row) >= grid.screen_lines() || usize::from(col) >= grid.columns() {
        return None;
    }
    let cells = &grid[line];
    let target = cells[Column(usize::from(col))].hyperlink()?;
    let same = |x: usize| cells[Column(x)].hyperlink().is_some_and(|h| h == target);
    let mut start = usize::from(col);
    while start > 0 && same(start - 1) {
        start -= 1;
    }
    let mut end = usize::from(col);
    while end + 1 < grid.columns() && same(end + 1) {
        end += 1;
    }
    Some((
        target.uri().to_owned(),
        Point::new(line, Column(start))..=Point::new(line, Column(end)),
    ))
}

/// Only web and mail links open: a program in the pane (an agent) chooses the URI, and
/// `file:` or a custom scheme would run whatever the OS maps it to.
#[must_use]
pub fn openable(uri: &str) -> bool {
    let lower = uri.trim().to_ascii_lowercase();
    ["http://", "https://", "mailto:"]
        .iter()
        .any(|p| lower.starts_with(p))
        && !uri.chars().any(char::is_control)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_link_and_its_extent() {
        let mut s = Screen::new(30, 2, 10);
        let _ = s.write(b"see \x1b]8;;https://example.com/a\x1b\\the docs\x1b]8;;\x1b\\ now");
        let (uri, m) = link_at(&s, 6, 0).unwrap();
        assert_eq!(uri, "https://example.com/a");
        assert_eq!((m.start().column.0, m.end().column.0), (4, 11));
        assert!(link_at(&s, 1, 0).is_none());
        assert!(link_at(&s, 13, 0).is_none());
        assert!(link_at(&s, 99, 9).is_none());
    }

    #[test]
    fn only_web_and_mail_links_open() {
        assert!(openable("https://github.com/x"));
        assert!(openable("HTTP://a"));
        assert!(openable("mailto:a@b.c"));
        assert!(!openable("file:///Applications/Calculator.app"));
        assert!(!openable("vscode://x"));
        assert!(!openable("javascript:alert(1)"));
        assert!(!openable("https://a\n"));
    }

    #[test]
    fn osc52_reaches_the_pane_but_never_reads() {
        let mut s = Screen::new(10, 2, 10);
        // "hi" in base64.
        let out = s.write(b"\x1b]52;c;aGk=\x07");
        assert_eq!(out.clipboard.as_deref(), Some("hi"));
        let out = s.write(b"\x1b]52;c;?\x07");
        assert!(out.clipboard.is_none());
        assert!(out.reply.is_empty(), "a read request gets no answer");
    }
}
