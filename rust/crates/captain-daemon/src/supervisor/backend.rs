//! What the supervisor needs from the terminal stack. [`MuxBackend`] is captain-mux's pty and
//! emulator (`captain_mux::pty::Pty`, `captain_mux::screen::Screen`), so the daemon and the
//! desktop app share one emulator. [`PlainScreen`] is a line buffer for tests.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Mutex;

use captain_adapters::{Cursor, ScreenProbe};
pub use captain_mux::status::ProgramStatus;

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
    /// What a full-screen program drew, as text that scrolls; `None` when it is not full-screen.
    fn conversation_ansi(&self) -> Option<String> {
        None
    }
    /// Not inside an escape sequence: a keyframe taken now replays cleanly.
    fn at_ground(&self) -> bool;
    /// OSC 7501 status reports parsed by the writes since the last call.
    fn take_status(&mut self) -> Vec<ProgramStatus> {
        Vec::new()
    }
}

pub trait Backend: Send + Sync {
    fn spawn_pty(&self, spec: &PtySpec) -> std::io::Result<Box<dyn PtyProcess>>;
    fn screen(&self, cols: u16, rows: u16, scrollback: usize) -> Box<dyn Screen>;
}

/// The real stack: captain-mux's pty and its alacritty-based emulator, shared with the desktop app.
#[derive(Debug, Default)]
pub struct MuxBackend;

impl Backend for MuxBackend {
    fn spawn_pty(&self, spec: &PtySpec) -> std::io::Result<Box<dyn PtyProcess>> {
        let pty = captain_mux::pty::Pty::spawn(&captain_mux::pty::PtySpec {
            argv: spec.argv.clone(),
            cwd: Some(spec.cwd.clone()),
            env: captain_mux::pty::Env::Exact(
                spec.env
                    .iter()
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect(),
            ),
            cols: spec.cols,
            rows: spec.rows,
        })?;
        let pid = i32::try_from(pty.pid()).map_err(std::io::Error::other)?;
        let reader = pty.reader()?;
        Ok(Box::new(MuxPty {
            pid,
            reader: Mutex::new(Some(reader)),
            pty: Mutex::new(pty),
        }))
    }

    fn screen(&self, cols: u16, rows: u16, scrollback: usize) -> Box<dyn Screen> {
        Box::new(MuxScreen(
            captain_mux::screen::Screen::new(cols, rows, scrollback),
            Vec::new(),
        ))
    }
}

struct MuxPty {
    pid: i32,
    reader: Mutex<Option<Box<dyn Read + Send>>>,
    pty: Mutex<captain_mux::pty::Pty>,
}

fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl PtyProcess for MuxPty {
    fn pid(&self) -> i32 {
        self.pid
    }

    fn take_reader(&self) -> Option<Box<dyn Read + Send>> {
        lock(&self.reader).take()
    }

    fn write(&self, bytes: &[u8]) -> std::io::Result<()> {
        lock(&self.pty).write(bytes)
    }

    fn resize(&self, cols: u16, rows: u16) {
        if let Err(e) = lock(&self.pty).resize(cols, rows) {
            tracing::debug!(pid = self.pid, error = %e, "pty resize failed");
        }
    }

    /// Reaped by pid, not through the pty's own `wait`: that needs the pty exclusively, and the
    /// lock would then block every write until the child exits.
    fn wait(&self) -> Exit {
        use nix::sys::wait::{WaitStatus, waitpid};
        let pid = nix::unistd::Pid::from_raw(self.pid);
        loop {
            match waitpid(pid, None) {
                Ok(WaitStatus::Exited(_, code)) => {
                    return Exit {
                        code: Some(code),
                        signal: None,
                    };
                }
                Ok(WaitStatus::Signaled(_, sig, _)) => {
                    return Exit {
                        code: None,
                        signal: Some(sig as i32),
                    };
                }
                Ok(_) | Err(nix::errno::Errno::EINTR) => {}
                // Already reaped (ECHILD): nothing more to learn.
                Err(_) => {
                    return Exit {
                        code: None,
                        signal: None,
                    };
                }
            }
        }
    }
}

struct MuxScreen(captain_mux::screen::Screen, Vec<ProgramStatus>);

impl Screen for MuxScreen {
    fn write(&mut self, bytes: &[u8]) -> Vec<u8> {
        let out = self.0.write(bytes);
        self.1.extend(out.status);
        out.reply
    }

    fn take_status(&mut self) -> Vec<ProgramStatus> {
        std::mem::take(&mut self.1)
    }

    fn resize(&mut self, cols: u16, rows: u16) {
        self.0.resize(cols, rows);
    }

    fn size(&self) -> (u16, u16) {
        self.0.size()
    }

    fn probe(&self) -> ScreenProbe {
        let p = self.0.probe();
        ScreenProbe {
            lines: p.lines,
            cursor: Cursor {
                row: usize::from(p.cursor.row),
                col: usize::from(p.cursor.col),
            },
            cols: p.cols,
            rows: p.rows,
        }
    }

    fn text(&self, n: usize) -> String {
        self.0.text(n)
    }

    fn snapshot_ansi(&self, scrollback: bool) -> String {
        self.0.snapshot_ansi(scrollback)
    }

    fn conversation_ansi(&self) -> Option<String> {
        self.0.conversation_ansi()
    }

    fn at_ground(&self) -> bool {
        self.0.at_ground()
    }
}

/// A line buffer, not an emulator: escape sequences are dropped, `\r\n` ends a line.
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
