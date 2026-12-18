//! One pane = one pty + one terminal emulator. The emulator lives on the server's main thread;
//! the pty is read on its own thread so a busy program never stalls the others.

use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::mpsc::{Sender, SyncSender};
use std::thread;

use alacritty_terminal::event::{Event as TermEvent, EventListener};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{Processor, Rgb};
use anyhow::{Context, Result};
use portable_pty::{ChildKiller, CommandBuilder, MasterPty, PtySize, native_pty_system};

use crate::layout::PaneId;
use crate::server::Ev;

/// What a pane's threads and emulator report back to the server loop.
#[derive(Debug)]
pub enum PaneEvent {
    Output(PaneId, Vec<u8>),
    Exited(PaneId),
    /// Replies the emulator owes the program (device attributes, cursor position, colour queries).
    Reply(PaneId, Vec<u8>),
    Title(PaneId, Option<String>),
    Bell(PaneId),
}

/// Colours the outer terminal reported, so colour queries from programs get a truthful answer.
#[derive(Clone, Copy, Debug)]
pub struct OuterColors {
    pub fg: Rgb,
    pub bg: Rgb,
}

impl Default for OuterColors {
    fn default() -> Self {
        Self {
            fg: Rgb {
                r: 0xe5,
                g: 0xe5,
                b: 0xe5,
            },
            bg: Rgb { r: 0, g: 0, b: 0 },
        }
    }
}

#[derive(Clone)]
#[allow(missing_debug_implementations)] // holds a channel sender only
pub struct Listener {
    id: PaneId,
    tx: Sender<PaneEvent>,
    colors: OuterColors,
    size: (u16, u16),
}

impl EventListener for Listener {
    fn send_event(&self, event: TermEvent) {
        let msg = match event {
            TermEvent::PtyWrite(s) => PaneEvent::Reply(self.id, s.into_bytes()),
            TermEvent::ColorRequest(index, fmt) => {
                let rgb = match index {
                    257 => self.colors.bg,
                    256 | 258 => self.colors.fg,
                    i => xterm_color(i),
                };
                PaneEvent::Reply(self.id, fmt(rgb).into_bytes())
            }
            TermEvent::TextAreaSizeRequest(fmt) => {
                let ws = alacritty_terminal::event::WindowSize {
                    num_lines: self.size.1,
                    num_cols: self.size.0,
                    cell_width: 8,
                    cell_height: 16,
                };
                PaneEvent::Reply(self.id, fmt(ws).into_bytes())
            }
            TermEvent::Title(t) => PaneEvent::Title(self.id, Some(t)),
            TermEvent::ResetTitle => PaneEvent::Title(self.id, None),
            TermEvent::Bell => PaneEvent::Bell(self.id),
            _ => return,
        };
        // The server loop owns the receiver for its whole life; a send failure means shutdown.
        let _ = self.tx.send(msg);
    }
}

/// The xterm 256-colour palette, for programs that query a palette entry nobody set.
fn xterm_color(i: usize) -> Rgb {
    const BASE: [(u8, u8, u8); 16] = [
        (0, 0, 0),
        (205, 0, 0),
        (0, 205, 0),
        (205, 205, 0),
        (0, 0, 238),
        (205, 0, 205),
        (0, 205, 205),
        (229, 229, 229),
        (127, 127, 127),
        (255, 0, 0),
        (0, 255, 0),
        (255, 255, 0),
        (92, 92, 255),
        (255, 0, 255),
        (0, 255, 255),
        (255, 255, 255),
    ];
    let (r, g, b) = match i {
        0..=15 => BASE[i],
        16..=231 => {
            let n = i - 16;
            let level = |v: usize| {
                if v == 0 {
                    0
                } else {
                    u8::try_from(55 + v * 40).unwrap_or(255)
                }
            };
            (level(n / 36), level((n / 6) % 6), level(n % 6))
        }
        232..=255 => {
            let v = u8::try_from(8 + (i - 232) * 10).unwrap_or(255);
            (v, v, v)
        }
        _ => (0, 0, 0),
    };
    Rgb { r, g, b }
}

#[derive(Debug, Clone, Copy)]
pub struct TermSize {
    pub cols: u16,
    pub rows: u16,
}

impl Dimensions for TermSize {
    fn total_lines(&self) -> usize {
        usize::from(self.rows)
    }
    fn screen_lines(&self) -> usize {
        usize::from(self.rows)
    }
    fn columns(&self) -> usize {
        usize::from(self.cols)
    }
}

#[allow(missing_debug_implementations)] // pty handles and the emulator have no useful Debug
pub struct Pane {
    pub id: PaneId,
    pub term: Term<Listener>,
    parser: Processor,
    master: Box<dyn MasterPty + Send>,
    writer: Box<dyn Write + Send>,
    killer: Box<dyn ChildKiller + Send + Sync>,
    pub title: String,
    pub size: (u16, u16),
    pub dirty: bool,
}

#[derive(Debug, Clone)]
pub struct Spawn {
    pub argv: Vec<String>,
    pub cwd: Option<PathBuf>,
}

impl Pane {
    pub fn spawn(
        id: PaneId,
        spawn: &Spawn,
        cols: u16,
        rows: u16,
        colors: OuterColors,
        events: Sender<PaneEvent>,
        output: SyncSender<Ev>,
    ) -> Result<Pane> {
        let cols = cols.max(2);
        let rows = rows.max(1);
        let pair = native_pty_system()
            .openpty(PtySize {
                rows,
                cols,
                pixel_width: 0,
                pixel_height: 0,
            })
            .context("openpty")?;
        let mut cmd = match spawn.argv.split_first() {
            Some((prog, args)) => {
                let mut c = CommandBuilder::new(prog);
                c.args(args);
                c
            }
            None => CommandBuilder::new_default_prog(),
        };
        if let Some(cwd) = &spawn.cwd {
            cmd.cwd(cwd);
        }
        cmd.env("TERM", "xterm-256color");
        cmd.env("COLORTERM", "truecolor");
        cmd.env("CAPTAIN_MUX_PANE", id.to_string());
        // A program inside a pane must not think it is inside tmux and switch to tmux passthrough.
        cmd.env_remove("TMUX");
        let child = pair.slave.spawn_command(cmd).context("spawn")?;
        let killer = child.clone_killer();
        drop(pair.slave);
        let mut reader = pair.master.try_clone_reader().context("pty reader")?;
        let writer = pair.master.take_writer().context("pty writer")?;

        let exit_tx = output.clone();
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
                            if output
                                .send(Ev::Pane(PaneEvent::Output(id, buf[..n].to_vec())))
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
                let mut child = child;
                let _ = child.wait();
                let _ = exit_tx.send(Ev::Pane(PaneEvent::Exited(id)));
            })
            .context("pty thread")?;

        let listener = Listener {
            id,
            tx: events,
            colors,
            size: (cols, rows),
        };
        let config = Config {
            kitty_keyboard: true,
            ..Config::default()
        };
        let term = Term::new(config, &TermSize { cols, rows }, listener);
        let title = spawn.argv.first().map_or_else(
            || "shell".to_string(),
            |p| p.rsplit('/').next().unwrap_or(p).to_string(),
        );
        Ok(Pane {
            id,
            term,
            parser: Processor::new(),
            master: pair.master,
            writer,
            killer,
            title,
            size: (cols, rows),
            dirty: true,
        })
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.parser.advance(&mut self.term, bytes);
        self.dirty = true;
    }

    pub fn write(&mut self, bytes: &[u8]) {
        // A write error means the program is gone; the reader thread reports the exit.
        let _ = self.writer.write_all(bytes);
        let _ = self.writer.flush();
    }

    pub fn resize(&mut self, cols: u16, rows: u16) {
        let cols = cols.max(2);
        let rows = rows.max(1);
        if self.size == (cols, rows) {
            return;
        }
        self.size = (cols, rows);
        self.term.resize(TermSize { cols, rows });
        let _ = self.master.resize(PtySize {
            rows,
            cols,
            pixel_width: 0,
            pixel_height: 0,
        });
        self.dirty = true;
    }

    pub fn kill(&mut self) {
        let _ = self.killer.kill();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn palette_matches_xterm() {
        assert_eq!(xterm_color(196), Rgb { r: 255, g: 0, b: 0 });
        assert_eq!(xterm_color(232), Rgb { r: 8, g: 8, b: 8 });
        assert_eq!(xterm_color(1), Rgb { r: 205, g: 0, b: 0 });
    }
}
