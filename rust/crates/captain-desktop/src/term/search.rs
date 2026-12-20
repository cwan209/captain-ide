//! ⌘F in a pane: find text in the scrollback and the screen, step through matches, and say which
//! cells to highlight. Platform-free (alacritty's own DFA search over the grid), so it is tested
//! without a window. The query is literal text; all-lowercase matches any case, as in alacritty.

use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Direction, Line, Point, Side};
use alacritty_terminal::term::search::{Match, RegexIter, RegexSearch};
use captain_mux::screen::Screen;

/// Searching further than this many lines from the start point gives up, so one keystroke in
/// the search box never stalls a 10k-line scrollback.
const MAX_LINES: usize = 20_000;

#[derive(Default)]
pub struct Search {
    query: String,
    regex: Option<RegexSearch>,
    /// The match the person is on.
    pub current: Option<Match>,
}

impl std::fmt::Debug for Search {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Search")
            .field("query", &self.query)
            .field("current", &self.current)
            .finish_non_exhaustive()
    }
}

/// Which way ⏎ / ⇧⏎ steps: up is older output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Older,
    Newer,
}

impl Search {
    #[must_use]
    pub fn query(&self) -> &str {
        &self.query
    }

    /// A new query starts over from the live screen's bottom.
    pub fn set_query(&mut self, query: &str) {
        if query == self.query {
            return;
        }
        query.clone_into(&mut self.query);
        self.current = None;
        self.regex = if query.is_empty() {
            None
        } else {
            RegexSearch::new(&escape(query)).ok()
        };
    }

    /// Moves to the next match (wrapping) and scrolls it into view. `None`: no match at all.
    pub fn step(&mut self, screen: &mut Screen, step: Step) -> Option<Match> {
        let regex = self.regex.as_mut()?;
        let term = screen.term();
        let (dir, side) = match step {
            Step::Older => (Direction::Left, Side::Left),
            Step::Newer => (Direction::Right, Side::Right),
        };
        let origin = match (&self.current, step) {
            (Some(m), Step::Older) => before(*m.start(), term),
            (Some(m), Step::Newer) => after(*m.end(), term),
            // First step from the bottom right corner: the newest match.
            (None, _) => Point::new(term.bottommost_line(), Column(term.columns() - 1)),
        };
        let found = term.search_next(regex, origin, dir, side, Some(MAX_LINES))?;
        let delta = reveal_delta(
            found.start().line.0,
            screen.display_offset(),
            term.screen_lines(),
        );
        if delta != 0 {
            screen.scroll(Scroll::Delta(delta));
        }
        self.current = Some(found.clone());
        Some(found)
    }

    /// Every match on the lines now in view, for highlighting.
    pub fn visible(&mut self, screen: &Screen) -> Vec<Match> {
        let Some(regex) = self.regex.as_mut() else {
            return Vec::new();
        };
        let term = screen.term();
        let off = i32::try_from(screen.display_offset()).unwrap_or(i32::MAX);
        let rows = i32::try_from(term.screen_lines()).unwrap_or(i32::MAX);
        let start = Point::new(Line(-off), Column(0));
        let end = Point::new(Line(rows - 1 - off), Column(term.columns() - 1));
        RegexIter::new(start, end, Direction::Right, term, regex)
            .take(1000)
            .collect()
    }
}

/// The cell before `p`, wrapping from the oldest line's start to the newest line's end.
fn before<T>(p: Point, term: &alacritty_terminal::Term<T>) -> Point {
    let last = Column(term.columns() - 1);
    match (p.column.0, p.line) {
        (0, l) if l <= term.topmost_line() => Point::new(term.bottommost_line(), last),
        (0, l) => Point::new(l - 1, last),
        (c, l) => Point::new(l, Column(c - 1)),
    }
}

fn after<T>(p: Point, term: &alacritty_terminal::Term<T>) -> Point {
    match (p.column.0 + 1 >= term.columns(), p.line) {
        (true, l) if l >= term.bottommost_line() => Point::new(term.topmost_line(), Column(0)),
        (true, l) => Point::new(l + 1, Column(0)),
        (false, l) => Point::new(l, Column(p.column.0 + 1)),
    }
}

/// How far to scroll (positive = back into history) so grid line `line` is on screen, given
/// the current scroll `offset` and `rows` on screen. Lands with a few lines of context.
#[must_use]
pub fn reveal_delta(line: i32, offset: usize, rows: usize) -> i32 {
    let off = i32::try_from(offset).unwrap_or(i32::MAX);
    let rows = i32::try_from(rows).unwrap_or(i32::MAX);
    let (top, bottom) = (-off, rows - 1 - off);
    let context = (rows / 4).min(3);
    if line < top {
        // alacritty stops at the oldest line by itself.
        top - line + context
    } else if line > bottom {
        // Never past the live screen.
        -(line - bottom + context).min(off)
    } else {
        0
    }
}

/// The query as a literal pattern for alacritty's regex search.
fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if "\\.+*?()|[]{}^$#&-~".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn screen_with(lines: &[&str], rows: u16) -> Screen {
        let mut scr = Screen::new(20, rows, 100);
        let text = lines.join("\r\n");
        let _ = scr.write(text.as_bytes());
        scr
    }

    #[test]
    fn steps_from_newest_to_older_and_wraps() {
        let mut scr = screen_with(&["foo one", "bar", "foo two", "baz"], 4);
        let mut search = Search::default();
        search.set_query("foo");
        let a = search.step(&mut scr, Step::Older).unwrap();
        assert_eq!(a.start().line, Line(2), "the newest first");
        let b = search.step(&mut scr, Step::Older).unwrap();
        assert_eq!(b.start().line, Line(0));
        let c = search.step(&mut scr, Step::Older).unwrap();
        assert_eq!(c.start().line, Line(2), "wraps around");
        let d = search.step(&mut scr, Step::Newer).unwrap();
        assert_eq!(d.start().line, Line(0), "wraps the other way too");
    }

    #[test]
    fn a_match_in_scrollback_scrolls_into_view() {
        let mut lines = vec!["needle here"];
        lines.extend(std::iter::repeat_n("filler", 30));
        let mut scr = screen_with(&lines, 5);
        assert_eq!(scr.display_offset(), 0);
        let mut search = Search::default();
        search.set_query("needle");
        let m = search.step(&mut scr, Step::Older).unwrap();
        assert!(m.start().line.0 < -20, "{m:?}");
        let off = i32::try_from(scr.display_offset()).unwrap();
        assert!(m.start().line.0 >= -off && m.start().line.0 < 5 - off);
        assert_eq!(search.visible(&scr).len(), 1);
    }

    #[test]
    fn lowercase_ignores_case_and_punctuation_is_literal() {
        let mut scr = screen_with(&["Error: a.b(c)", "axb"], 3);
        let mut search = Search::default();
        search.set_query("error");
        assert!(search.step(&mut scr, Step::Older).is_some());
        search.set_query("a.b(c)");
        let m = search.step(&mut scr, Step::Older).unwrap();
        assert_eq!(m.start().line, Line(0), "`.` did not match the x in axb");
        search.set_query("Missing");
        assert!(search.step(&mut scr, Step::Older).is_none());
        search.set_query("");
        assert!(search.visible(&scr).is_empty());
    }

    #[test]
    fn finds_chinese() {
        let mut scr = screen_with(&["日志：构建失败", "ok"], 3);
        let mut search = Search::default();
        search.set_query("失败");
        assert!(search.step(&mut scr, Step::Older).is_some());
    }

    #[test]
    fn reveal_keeps_context_and_stops_at_live() {
        assert_eq!(reveal_delta(0, 0, 10), 0);
        assert_eq!(reveal_delta(-5, 0, 10), 5 + 2);
        assert_eq!(reveal_delta(12, 4, 10), -4, "not past the live screen");
    }
}
