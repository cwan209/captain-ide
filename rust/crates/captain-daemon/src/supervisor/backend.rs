//! What the supervisor needs from the terminal stack. captain-mux provides both pieces
//! (`captain_mux::pty::Pty`, `captain_mux::screen::Screen`, agreed with L1 on 12/18) so the daemon
//! and the TUI share one emulator; until that lands on main, [`PlainScreen`] stands in for the
//! screen and pty runs are refused.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;

use captain_adapters::{Cursor, ScreenProbe};

#[derive(Debug, Clone)]
pub struct PtySpec {
    pub argv: Vec<String>,
    pub cwd: PathBuf,
    /// The complete environment: the child inherits nothing else.
    pub env: BTreeMap<String, String>,
    pub cols: u16,
    pub rows: u16,
}

/// How a process ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Exit {
    pub code: Option<i32>,
    pub signal: Option<i32>,
}

/// A child in a pty. It is a session and process-group leader, so `-pid` reaches its group.
pub trait PtyProcess: Send + Sync {
    fn pid(&self) -> i32;
    /// The output side, once.
    fn take_reader(&self) -> Option<Box<dyn Read + Send>>;
    fn write(&self, bytes: &[u8]) -> std::io::Result<()>;
    fn resize(&self, cols: u16, rows: u16);
    /// Blocks until the child exits.
    fn wait(&self) -> Exit;
}

/// A headless terminal emulator.
pub trait Screen: Send {
    /// Feed output; returns the replies the program is owed (DA, DSR, colour queries), which must
    /// be written back to the pty or the program can stall waiting for them.
    fn write(&mut self, bytes: &[u8]) -> Vec<u8>;
    fn resize(&mut self, cols: u16, rows: u16);
    fn size(&self) -> (u16, u16);
    /// The visible rows (trailing spaces trimmed) and the cursor.
    fn probe(&self) -> ScreenProbe;
    /// The last `n` lines including scrollback, trailing empty lines dropped.
    fn text(&self, n: usize) -> String;
    /// Bytes that reproduce the screen on a fresh terminal of the same size.
    fn snapshot_ansi(&self, scrollback: bool) -> String;
    /// Not inside an escape sequence: a keyframe taken now replays cleanly.
    fn at_ground(&self) -> bool;
}

pub trait Backend: Send + Sync {
    fn spawn_pty(&self, spec: &PtySpec) -> std::io::Result<Box<dyn PtyProcess>>;
    fn screen(&self, cols: u16, rows: u16, scrollback: usize) -> Box<dyn Screen>;
}

/// Until captain-mux's library lands: headless runs work, pty runs are refused.
#[derive(Debug, Default)]
pub struct InterimBackend;

impl Backend for InterimBackend {
    fn spawn_pty(&self, _: &PtySpec) -> std::io::Result<Box<dyn PtyProcess>> {
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "pty runs need captain-mux's pty (not merged yet)",
        ))
    }

    fn screen(&self, cols: u16, rows: u16, scrollback: usize) -> Box<dyn Screen> {
        Box::new(PlainScreen::new(cols, rows, scrollback))
    }
}

/// A line buffer, not an emulator: escape sequences are dropped, `\r\n` ends a line. Enough for
/// headless runs, whose output is plain text the supervisor wrote itself.
#[derive(Debug)]
pub struct PlainScreen {
    cols: u16,
    rows: u16,
    scrollback: usize,
    lines: Vec<String>,
    in_escape: bool,
}

impl PlainScreen {
    #[must_use]
    pub fn new(cols: u16, rows: u16, scrollback: usize) -> Self {
        Self {
            cols,
            rows,
            scrollback,
            lines: vec![String::new()],
            in_escape: false,
        }
    }
}

impl Screen for PlainScreen {
    fn write(&mut self, bytes: &[u8]) -> Vec<u8> {
        for c in String::from_utf8_lossy(bytes).chars() {
            if self.in_escape {
                // Final byte of a CSI or a two-byte escape.
                if c.is_ascii_alphabetic() || c == '~' {
                    self.in_escape = false;
                }
                continue;
            }
            match c {
                '\u{1b}' => self.in_escape = true,
                '\n' => self.lines.push(String::new()),
                '\r' => {}
                c => {
                    if let Some(l) = self.lines.last_mut() {
                        l.push(c);
                    }
                }
            }
        }
        let keep = self.scrollback + usize::from(self.rows);
        if self.lines.len() > keep {
            let drop = self.lines.len() - keep;
            self.lines.drain(..drop);
        }
        Vec::new()
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.cols = cols;
        self.rows = rows;
    }

    fn size(&self) -> (u16, u16) {
        (self.cols, self.rows)
    }

    fn probe(&self) -> ScreenProbe {
        let rows = usize::from(self.rows);
        let start = self.lines.len().saturating_sub(rows);
        let mut lines: Vec<String> = self
            .lines
            .iter()
            .skip(start)
            .map(|l| l.trim_end().to_owned())
            .collect();
        let row = lines.len().saturating_sub(1);
        let col = self.lines.last().map_or(0, |l| l.chars().count());
        lines.resize(rows, String::new());
        ScreenProbe {
            lines,
            cursor: Cursor { row, col },
            cols: self.cols,
            rows: self.rows,
        }
    }

    fn text(&self, n: usize) -> String {
        let start = self.lines.len().saturating_sub(n);
        let mut lines: Vec<&str> = self
            .lines
            .iter()
            .skip(start)
            .map(|l| l.trim_end())
            .collect();
        while lines.last().is_some_and(|l| l.is_empty()) {
            lines.pop();
        }
        lines.join("\n")
    }

    fn snapshot_ansi(&self, scrollback: bool) -> String {
        let rows = usize::from(self.rows);
        let start = if scrollback {
            0
        } else {
            self.lines.len().saturating_sub(rows)
        };
        self.lines.get(start..).unwrap_or_default().join("\r\n")
    }

    fn at_ground(&self) -> bool {
        !self.in_escape
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_screen_keeps_text() {
        let mut s = PlainScreen::new(80, 3, 2);
        s.write(b"one\r\n\x1b[31mtwo\x1b[0m\r\nthree");
        assert_eq!(s.text(10), "one\ntwo\nthree");
        let p = s.probe();
        assert_eq!(p.lines, vec!["one", "two", "three"]);
        assert_eq!((p.cursor.row, p.cursor.col), (2, 5));
        s.write(b"\r\n4\r\n5\r\n6\r\n");
        assert_eq!(s.text(100), "three\n4\n5\n6", "scrollback 2 + 3 rows");
        assert_eq!(s.snapshot_ansi(false), "5\r\n6\r\n");
        assert!(s.at_ground());
        s.write(b"\x1b[");
        assert!(!s.at_ground());
    }
}
