//! One pane = one [`Pty`] + one [`Screen`]. The screen lives on the server's main thread; the pty
//! is read on its own thread so a busy program never stalls the others.

use std::io::Read;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
use std::thread;

use anyhow::{Context, Result};

use crate::layout::PaneId;
use crate::pty::{Env, Pty, PtySpec};
use crate::screen::{OuterColors, Output, Screen, Title};
use crate::server::Ev;

/// What a pane's reader thread reports to the server loop.
#[derive(Debug)]
/// Events name the pty by its serial, not the pane: a respawned pane keeps its id, and the old
/// pty's late output or exit must not touch the new program.
pub enum PaneEvent {
    Output(u64, Vec<u8>),
    Exited(u64),
}

#[derive(Debug, Clone, Default)]
pub struct Spawn {
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Added to the inherited environment.
    pub env: Vec<(String, String)>,
}

const SCROLLBACK: usize = 10_000;

/// Variables naming the terminal window the server was started from. A pane is not that window:
/// with macOS's `TERM_SESSION_ID` every zsh pane saved and restored the same session file, and
/// they all deleted it from under each other. tmux likewise sets its own `TERM_PROGRAM`.
const OUTER_TERMINAL_VARS: &[&str] = &[
    "TERM_PROGRAM",
    "TERM_PROGRAM_VERSION",
    "TERM_SESSION_ID",
    "ITERM_SESSION_ID",
    "ITERM_PROFILE",
    "LC_TERMINAL",
    "LC_TERMINAL_VERSION",
    "KITTY_WINDOW_ID",
    "KITTY_PID",
    "KITTY_LISTEN_ON",
    "WEZTERM_PANE",
    "WEZTERM_UNIX_SOCKET",
    "ALACRITTY_WINDOW_ID",
    "ALACRITTY_SOCKET",
    "GHOSTTY_RESOURCES_DIR",
    "WINDOWID",
    "TMUX",
    "TMUX_PANE",
];

#[derive(Debug)]
pub struct Pane {
    pub id: PaneId,
    pub tag: Option<String>,
    pub no_split: bool,
    pub serial: u64,
    pub screen: Screen,
    pty: Pty,
    pub title: String,
    pub dirty: bool,
}

static SERIAL: AtomicU64 = AtomicU64::new(1);

fn start(
    id: PaneId,
    spawn: &Spawn,
    cols: u16,
    rows: u16,
    events: SyncSender<Ev>,
) -> Result<(Pty, u64)> {
    let serial = SERIAL.fetch_add(1, Ordering::Relaxed);
    // vars() would panic on a non-UTF-8 value; such a variable is dropped instead.
    let mut env: Vec<(String, String)> = std::env::vars_os()
        .filter_map(|(k, v)| Some((k.into_string().ok()?, v.into_string().ok()?)))
        .filter(|(k, _)| !OUTER_TERMINAL_VARS.contains(&k.as_str()))
        .collect();
    env.extend([
        ("TERM".to_string(), "xterm-256color".to_string()),
        ("COLORTERM".to_string(), "truecolor".to_string()),
        ("TERM_PROGRAM".to_string(), "capi-mux".to_string()),
        ("CAPTAIN_MUX_PANE".to_string(), id.to_string()),
    ]);
    env.extend(spawn.env.iter().cloned());
    let pty = Pty::spawn(&PtySpec {
        argv: spawn.argv.clone(),
        cwd: spawn.cwd.clone(),
        env: Env::Exact(env),
        cols,
        rows,
    })
    .context("spawn")?;
    let mut reader = pty.reader().context("pty reader")?;
    thread::Builder::new()
        .name(format!("pty-{id}"))
        .spawn(move || {
            let mut buf = vec![0u8; 64 * 1024];
            loop {
                match reader.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        // Bounded channel: a flood (`cat` of a huge file) blocks here and the
                        // kernel's pty buffer pushes back on the program instead of us buffering it.
                        if events
                            .send(Ev::Pane(PaneEvent::Output(serial, buf[..n].to_vec())))
                            .is_err()
                        {
                            return;
                        }
                    }
                }
            }
            let _ = events.send(Ev::Pane(PaneEvent::Exited(serial)));
        })
        .context("pty thread")?;
    Ok((pty, serial))
}

fn title_of(spawn: &Spawn) -> String {
    spawn.argv.first().map_or_else(
        || "shell".to_string(),
        |p| p.rsplit('/').next().unwrap_or(p).to_string(),
    )
}

impl Pane {
    pub fn spawn(
        id: PaneId,
        spawn: &Spawn,
        cols: u16,
        rows: u16,
        colors: OuterColors,
        events: SyncSender<Ev>,
    ) -> Result<Pane> {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let (pty, serial) = start(id, spawn, cols, rows, events)?;
        Ok(Pane {
            id,
            tag: None,
            no_split: false,
            serial,
            screen: Screen::with_colors(cols, rows, SCROLLBACK, colors),
            pty,
            title: title_of(spawn),
            dirty: true,
        })
    }

    /// Runs a new program in this pane: same id, tag and size; fresh screen. The old program is
    /// hung up and reaped in the background.
    pub fn respawn(
        &mut self,
        spawn: &Spawn,
        colors: OuterColors,
        events: SyncSender<Ev>,
    ) -> Result<()> {
        let (cols, rows) = self.screen.size();
        let (pty, serial) = start(self.id, spawn, cols, rows, events)?;
        let old = std::mem::replace(&mut self.pty, pty);
        let _ = old.kill(libc::SIGHUP);
        reap(old);
        self.serial = serial;
        self.screen = Screen::with_colors(cols, rows, SCROLLBACK, colors);
        self.title = title_of(spawn);
        self.dirty = true;
        Ok(())
    }

    #[must_use]
    pub fn cwd(&self) -> Option<std::path::PathBuf> {
        self.pty.cwd()
    }

    /// How the program ended, if it has: the pty closing usually means it exited, but a
    /// program can close its terminal and live on.
    pub fn exit_status(&mut self) -> Option<crate::pty::Exit> {
        // The kernel closes a dying process's files before it becomes waitable, so the pty can
        // report EOF a moment before the exit status exists (seen under load). Wait briefly.
        for _ in 0..50 {
            match self.pty.try_wait() {
                Ok(Some(exit)) => return Some(exit),
                Ok(None) => std::thread::sleep(std::time::Duration::from_millis(4)),
                Err(_) => return None,
            }
        }
        None
    }

    #[must_use]
    pub fn pid(&self) -> u32 {
        self.pty.pid()
    }

    /// Parses program output and answers whatever the program asked its terminal.
    pub fn feed(&mut self, bytes: &[u8]) -> Output {
        let out = self.screen.write(bytes);
        if !out.reply.is_empty() {
            self.write(&out.reply);
        }
        if let Some(Title::Set(t)) = &out.title {
            self.title.clone_from(t);
        }
        self.dirty = true;
        out
    }

    pub fn write(&mut self, bytes: &[u8]) {
        // A write error means the program is gone; the reader thread reports the exit.
        let _ = self.pty.write(bytes);
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        if self.screen.size() == (cols, rows) {
            return;
        }
        self.screen.resize(cols, rows);
        let _ = self.pty.resize(cols, rows);
        self.dirty = true;
    }

    pub fn kill(&mut self) {
        let _ = self.pty.kill(libc::SIGHUP);
    }

    /// Waits for the program on a throwaway thread, so a closed pane leaves no zombie behind
    /// even when the program takes a moment to die.
    pub fn reap_later(self) {
        let mut pty = self.pty;
        let _ = thread::Builder::new().name("reap".into()).spawn(move || {
            let _ = pty.wait();
        });
    }
}

fn reap(mut pty: Pty) {
    let _ = thread::Builder::new().name("reap".into()).spawn(move || {
        let _ = pty.wait();
    });
}
