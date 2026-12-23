//! A full-screen program's screen as text that stays: rows in the ordinary buffer, which scroll.
//! For the last screen of a program made very tall before it goes, so that it drew all it had.

use alacritty_terminal::grid::Dimensions as _;
use alacritty_terminal::index::{Column, Line};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;

use super::{Screen, is_blank};
use crate::style::{Style, cell_style, sgr};

/// So many blank rows in a row are the room a program left above what it keeps at the bottom.
const GAP: i32 = 10;
impl Screen {
    /// The rows a program drew on the alternate screen, without the empty room and its footer, as
    /// bytes for the ordinary buffer of a terminal of any height. No modes: mouse reports would
    /// take the wheel from the scrollback. `None` when it is not on the alternate screen.
    #[must_use]
    pub fn conversation_ansi(&self) -> Option<String> {
        let grid = self.term.grid();
        if !self.mode().contains(TermMode::ALT_SCREEN) {
            return None;
        }
        let rows = i32::try_from(grid.screen_lines()).unwrap_or(0);
        let blank = |y: i32| {
            let row = &grid[Line(y)];
            (0..grid.columns()).all(|x| is_blank(&row[Column(x)]))
        };
        let end = (0..rows).rev().find(|y| !blank(*y)).map_or(0, |y| y + 1);
        let (from, to) = longest(0..end, blank);
        // Below the gap is what the program keeps at the bottom: its input box with a spinner and a
        // status line, of no use once it ended, or a question, which stays.
        let gone = self.input_box(to, end);
        let keep = |y: i32| {
            if to - from < GAP {
                return y < end;
            }
            // One blank row stays where the gap was.
            y < from || (!gone && (y == from || y >= to))
        };
        let mut out = String::from("\x1b[0m\x1b[H\x1b[2J\x1b[3J");
        let mut first = true;
        let mut wrapped = true;
        for y in (0..end).filter(|y| keep(*y)) {
            if !first && !wrapped {
                out.push_str("\r\n");
            }
            first = false;
            wrapped = self.row_ansi(y, &mut out);
            out.push_str("\x1b[0m");
        }
        Some(out)
    }

    /// Whether an input box stands in these rows: a prompt between two rules. A question has a rule
    /// above it only, and a prompt sign before the choice it is at.
    fn input_box(&self, from: i32, to: i32) -> bool {
        let grid = self.term.grid();
        let cols = grid.columns();
        let rule = |y: i32| {
            let row = &grid[Line(y)];
            row[Column(0)].c == '─'
                && (0..cols).filter(|x| row[Column(*x)].c == '─').count() > cols / 2
        };
        let rules: Vec<i32> = (from..to).filter(|y| rule(*y)).collect();
        rules.windows(2).any(|w| match w {
            [above, below] => {
                below - above > 1 && matches!(grid[Line(above + 1)][Column(0)].c, '❯' | '>')
            }
            _ => false,
        })
    }

    /// Whether a row goes on in the next one. Not when that one was emptied since: nothing would be
    /// written there, so a terminal that gets these bytes would stay on this row, and everything
    /// below would stand a row too high.
    fn goes_on(&self, y: i32) -> bool {
        let grid = self.term.grid();
        let last = Column(grid.columns() - 1);
        let wraps = |y: i32| grid[Line(y)][last].flags.contains(Flags::WRAPLINE);
        let end = i32::try_from(grid.screen_lines()).unwrap_or(0);
        wraps(y)
            && y + 1 < end
            && (wraps(y + 1) || (0..=last.0).any(|x| !is_blank(&grid[Line(y + 1)][Column(x)])))
    }

    /// One row with its colours and attributes; whether it goes on in the next one.
    pub(super) fn row_ansi(&self, y: i32, out: &mut String) -> bool {
        let grid = self.term.grid();
        let cols = grid.columns();
        let row = &grid[Line(y)];
        let wrapped = self.goes_on(y);
        // Trailing default blanks are left out unless the row wraps: the wrap only happens if
        // the full width is written.
        let mut end = cols;
        if !wrapped {
            while end > 0 && is_blank(&row[Column(end - 1)]) {
                end -= 1;
            }
        }
        let mut style: Option<Style> = None;
        let mut x = 0;
        while x < end {
            let c = &row[Column(x)];
            if c.flags.contains(Flags::WIDE_CHAR_SPACER) {
                x += 1;
                continue;
            }
            let s = cell_style(c, &self.term);
            if style != Some(s) {
                sgr(out, s);
                style = Some(s);
            }
            // A tab stays in its cell for copying; the cells it skipped follow as blanks.
            let ch = if matches!(c.c, '\0' | '\t')
                || c.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER)
            {
                ' '
            } else {
                c.c
            };
            out.push(ch);
            if let Some(zw) = c.zerowidth() {
                out.extend(zw.iter());
            }
            x += 1;
        }
        // Going on from the row above, a terminal may fill this whole row with the background the
        // text wrapped in.
        let first = -i32::try_from(grid.history_size()).unwrap_or(0);
        if end < cols && y > first && self.goes_on(y - 1) {
            out.push_str("\x1b[0m\x1b[K");
        }
        wrapped
    }
}

/// The longest run of rows `is` holds for, as (first, one past the last).
fn longest(rows: std::ops::Range<i32>, is: impl Fn(i32) -> bool) -> (i32, i32) {
    let mut best = (0, 0);
    let mut start = None;
    for y in rows {
        if !is(y) {
            start = None;
            continue;
        }
        let from = *start.get_or_insert(y);
        if y + 1 - from > best.1 - best.0 {
            best = (from, y + 1);
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tall(footer: &str) -> Screen {
        let mut s = Screen::new(20, 100, 0);
        let _ = s.write(b"\x1b[?1049h\x1b[?1000h\x1b[2J\x1b[H");
        for n in 1..=40 {
            let _ = s.write(format!("\x1b[32mline {n}\x1b[0m\r\n").as_bytes());
        }
        let _ = s.write(footer.as_bytes());
        s
    }

    fn replay(s: &Screen) -> Screen {
        let mut out = Screen::new(20, 10, 1000);
        let _ = out.write(s.conversation_ansi().unwrap().as_bytes());
        out
    }

    #[test]
    fn all_of_it_scrolls_and_the_input_box_is_left_out() {
        // With a spinner and its tip above it, as when stopped while a command runs.
        let rule = "─".repeat(20);
        let footer = format!(
            "\x1b[91;1H* Working\r\n  Tip: a tip that\r\n  goes on\r\n\r\n{rule}\r\n❯ \r\n{rule}\r\n\r\n  auto mode on"
        );
        let seen = replay(&tall(&footer));
        let text = seen.text(200);
        assert!(text.starts_with("line 1\nline 2\n"), "{text}");
        assert!(text.ends_with("line 40"), "{text}");
        assert!(
            !seen
                .mode()
                .intersects(TermMode::ALT_SCREEN | TermMode::MOUSE_REPORT_CLICK)
        );
    }

    #[test]
    fn a_question_at_the_bottom_stays() {
        let rule = "─".repeat(20);
        let ask = format!("\x1b[95;1H{rule}\r\nAllow this?\r\n❯ 1. Yes\r\n  2. No");
        let text = replay(&tall(&ask)).text(200);
        assert!(
            text.contains(&format!("line 40\n\n{rule}\nAllow this?")),
            "{text}"
        );
        assert!(text.ends_with("❯ 1. Yes\n  2. No"), "{text}");
    }

    #[test]
    fn long_lines_join_and_an_ordinary_screen_is_none() {
        let mut s = Screen::new(20, 30, 0);
        let _ = s.write(b"\x1b[?1049h\x1b[Habcdefghijklmnopqrstuvwxyz\r\nend");
        assert_eq!(replay(&s).text(50), "abcdefghijklmnopqrstuvwxyz\nend");
        assert!(Screen::new(20, 10, 0).conversation_ansi().is_none());
    }
}
