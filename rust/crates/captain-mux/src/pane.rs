//! One pane = one [`Pty`] + one [`Screen`]. The screen lives on the server's main thread; the pty
//! is read on its own thread so a busy program never stalls the others.

use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc::SyncSender;
use std::thread;

use anyhow::{Context, Result};

use crate::layout::PaneId;
use crate::pty::{Env, Pty, PtySpec};
use crate::screen::{OuterColors, Output, Screen, Title};
use crate::server::Ev;

/// What a pane's reader thread reports to the server loop.
#[derive(Debug)]
pub enum PaneEvent {
    Output(PaneId, Vec<u8>),
    Exited(PaneId),
}

#[derive(Debug, Clone, Default)]
pub struct Spawn {
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
    /// Added to the inherited environment.
    pub env: Vec<(String, String)>,
}

const SCROLLBACK: usize = 10_000;

#[derive(Debug)]
pub struct Pane {
    pub id: PaneId,
    pub screen: Screen,
    pty: Pty,
    pub title: String,
    pub dirty: bool,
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
        let mut env = vec![
            ("TERM".to_string(), "xterm-256color".to_string()),
            ("COLORTERM".to_string(), "truecolor".to_string()),
            ("CAPTAIN_MUX_PANE".to_string(), id.to_string()),
        ];
        env.extend(spawn.env.iter().cloned());
        let pty = Pty::spawn(&PtySpec {
            argv: spawn.argv.clone(),
            cwd: spawn.cwd.clone(),
            env: Env::Inherit(env),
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
                                .send(Ev::Pane(PaneEvent::Output(id, buf[..n].to_vec())))
                                .is_err()
                            {
                                return;
                            }
                        }
                    }
                }
                let _ = events.send(Ev::Pane(PaneEvent::Exited(id)));
            })
            .context("pty thread")?;

        let title = spawn.argv.first().map_or_else(
            || "shell".to_string(),
            |p| p.rsplit('/').next().unwrap_or(p).to_string(),
        );
        Ok(Pane {
            id,
            screen: Screen::with_colors(cols, rows, SCROLLBACK, colors),
            pty,
            title,
            dirty: true,
        })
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
