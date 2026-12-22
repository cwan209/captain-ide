//! What a click on a cell opens (an OSC 8 hyperlink, or an address or path in plain text, see
//! `ui::paths`) and OSC 52 clipboard writes. Platform-free.

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::Match;
use captain_mux::screen::Screen;

use crate::ui::paths::{self, Target};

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

/// Rows a program may have broken one long address or path into (Claude Code wraps by itself, so
/// the terminal does not know the rows belong together).
const MAX_ROWS: i32 = 6;
/// How close to the right edge a row broken by the program ends: Claude Code keeps a margin.
const EDGE: usize = 4;

/// What a click on a cell opens and the cells it covers: an OSC 8 link's own destination, else an
/// address or a path in the plain text there. Agents print most of theirs as plain text: Claude
/// Code sends OSC 8 only to terminals it knows, and Captain's is not one (Luke 12/22).
#[must_use]
pub fn target_at(screen: &Screen, col: u16, row: u16) -> Option<(Target, Match)> {
    if let Some((uri, cells)) = link_at(screen, col, row) {
        return Some((paths::from_uri(&uri)?, cells));
    }
    let grid = screen.term().grid();
    if usize::from(row) >= grid.screen_lines() || usize::from(col) >= grid.columns() {
        return None;
    }
    let line = Line(i32::from(row) - i32::try_from(grid.display_offset()).ok()?);
    let here = Point::new(line, Column(usize::from(col)));
    let find = |rows: &[Vec<(char, Point)>]| {
        let cells: Vec<&(char, Point)> = rows.iter().flatten().collect();
        // The right half of a wide character is its spacer: the character before it.
        let i = cells.iter().rposition(|(_, p)| *p <= here)?;
        if cells[i].1.line != line || here.column.0 - cells[i].1.column.0 > 1 {
            return None;
        }
        let text: Vec<char> = cells.iter().map(|(c, _)| *c).collect();
        let (range, target) = paths::at(&text, i)?;
        Some((target, cells[range.start].1..=cells[range.end - 1].1))
    };
    let own = find(&joined(screen, line, false));
    let across = find(&joined(screen, line, true));
    match (own, across) {
        // Both readings of a path: the file that exists decides.
        (Some((Target::File(own), cells)), Some((Target::File(mut refs), _))) => {
            refs.extend(
                own.into_iter()
                    .filter(|r| !refs.contains(r))
                    .collect::<Vec<_>>(),
            );
            Some((Target::File(refs), cells))
        }
        (own, across) => across.or(own),
    }
}

/// The row at `line` and the ones that go on from it: rows the terminal wrapped, and with `hard`
/// also rows the program seems to have broken in the middle of a word.
fn joined(screen: &Screen, line: Line, hard: bool) -> Vec<Vec<(char, Point)>> {
    let mut rows = vec![cells_of(screen, line)];
    let (mut top, mut bottom) = (line, line);
    while top > line - MAX_ROWS && top > screen.term().topmost_line() {
        let before = cells_of(screen, top - 1);
        let Some(skip) = goes_on(screen, top - 1, &before, &rows[0], hard) else {
            break;
        };
        rows[0].drain(..skip);
        rows.insert(0, before);
        top -= 1;
    }
    while bottom < line + MAX_ROWS && bottom < screen.term().bottommost_line() {
        let mut after = cells_of(screen, bottom + 1);
        let last = rows.last().map_or(&[][..], Vec::as_slice);
        let Some(skip) = goes_on(screen, bottom, last, &after, hard) else {
            break;
        };
        after.drain(..skip);
        rows.push(after);
        bottom += 1;
    }
    rows
}

/// Whether `next` carries on the text of `row` (at `line`): how many of its cells to skip, the
/// indentation a program repeats. A next row that starts with a plain word is prose.
fn goes_on(
    screen: &Screen,
    line: Line,
    row: &[(char, Point)],
    next: &[(char, Point)],
    hard: bool,
) -> Option<usize> {
    let grid = screen.term().grid();
    let last = Column(grid.columns() - 1);
    if grid[line][last].flags.contains(Flags::WRAPLINE) {
        return Some(0);
    }
    let (end, at) = row.last()?;
    if !hard || paths::is_delimiter(*end) || at.column.0 + EDGE < last.0 {
        return None;
    }
    let skip = next.iter().position(|(c, _)| *c != ' ')?;
    let word: Vec<char> = next[skip..]
        .iter()
        .map(|(c, _)| *c)
        .take_while(|c| !paths::is_delimiter(*c) || matches!(c, '=' | '?'))
        .collect();
    let prose = word
        .iter()
        .all(|c| !c.is_ascii() || c.is_ascii_alphabetic() || matches!(c, '.' | ':' | '!' | '?'))
        && !word[..word.len().saturating_sub(1)].contains(&'.');
    (!prose).then_some(skip)
}

/// A row's characters and where they are, without trailing blanks and wide characters' spacers.
fn cells_of(screen: &Screen, line: Line) -> Vec<(char, Point)> {
    let grid = screen.term().grid();
    let mut out: Vec<(char, Point)> = (0..grid.columns())
        .map(Column)
        .filter(|c| {
            !grid[line][*c]
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        })
        .map(|c| (grid[line][c].c, Point::new(line, c)))
        .collect();
    let len = out
        .iter()
        .rposition(|(c, _)| *c != ' ')
        .map_or(0, |p| p + 1);
    out.truncate(len);
    out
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

    /// What a click on the first cell of `needle` opens.
    fn click(s: &Screen, needle: &str) -> Option<Target> {
        let (rows, cols) = (s.term().screen_lines(), s.term().columns());
        for row in 0..rows {
            let cells = cells_of(s, Line(i32::try_from(row).unwrap()));
            let text: String = cells.iter().map(|(c, _)| *c).collect();
            if let Some(at) = text.find(needle) {
                let at = cells[text[..at].chars().count()].1.column.0;
                assert!(at < cols);
                return target_at(s, u16::try_from(at).unwrap(), u16::try_from(row).unwrap())
                    .map(|(t, _)| t);
            }
        }
        panic!("{needle} is not on the screen");
    }

    fn screen(cols: u16, text: &str) -> Screen {
        let mut s = Screen::new(cols, 8, 10);
        let _ = s.write(text.replace('\n', "\r\n").as_bytes());
        s
    }

    fn url(u: &str) -> Target {
        Target::Url(u.into())
    }

    fn files(t: Option<Target>) -> Vec<String> {
        match t {
            Some(Target::File(refs)) => refs.into_iter().map(|r| r.path).collect(),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn plain_addresses_and_paths_are_found_after_wide_characters_too() {
        let s = screen(60, "看 https://a.b/c。\n⏺ Update(src/foo.rs:81)\nand/or");
        assert_eq!(click(&s, "https"), Some(url("https://a.b/c")));
        assert_eq!(files(click(&s, "foo")), ["src/foo.rs"]);
        assert_eq!(click(&s, "and"), None);
        assert!(target_at(&s, 59, 0).is_none(), "blank cells past the text");
        assert!(target_at(&s, 99, 99).is_none());
    }

    #[test]
    fn an_address_wrapped_by_the_terminal_or_by_the_program_opens_whole() {
        let whole = Some(url("https://github.com/a/b/pull/12"));
        let soft = screen(20, "https://github.com/a/b/pull/12 ok");
        assert_eq!(click(&soft, "https"), whole);
        assert_eq!(click(&soft, "/b/pull"), whole);
        // Claude Code breaks the row itself, with a margin and an indentation.
        let hard = screen(24, "  https://github.com/a\n  /b/pull/12\n  ok");
        assert_eq!(click(&hard, "https"), whole);
        assert_eq!(click(&hard, "pull"), whole);
        let prose = screen(24, "  https://github.com/a\n  then go on");
        assert_eq!(click(&prose, "https"), Some(url("https://github.com/a")));
    }

    #[test]
    fn a_path_broken_across_rows_offers_both_readings() {
        let s = screen(24, "  wrote docs/plans/2026-\n  12-22/REPORT.md");
        assert_eq!(
            files(click(&s, "REPORT")),
            ["docs/plans/2026-12-22/REPORT.md", "12-22/REPORT.md"]
        );
    }

    #[test]
    fn an_osc8_link_goes_where_it_says_or_nowhere() {
        let s = screen(
            60,
            "\x1b]8;;file:///a/b.md\x1b\\doc\x1b]8;;\x1b\\ \x1b]8;;vscode://x\x1b\\https://a.b\x1b]8;;\x1b\\",
        );
        assert_eq!(files(click(&s, "doc")), ["/a/b.md"]);
        assert_eq!(click(&s, "https"), None, "the text does not stand in");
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
