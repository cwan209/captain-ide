//! `capi run attach <run>`: the run's pty in this terminal, raw passthrough (TECH_DESIGN §7.8).
//! Every byte goes to the agent except Ctrl+], which detaches. The same relay drives the panes that
//! follow a place rather than a run (`capi panel captain`, `capi panel agent <task>`).

use std::io::{IsTerminal, Read, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::Duration;

use captain_client::{CallOptions, ClientOptions, Env, TermEvent, TerminalConnection};
use captain_protocol::{CaptainError, ErrorCode};
use crossterm::terminal;
use serde_json::{Value, json};
use signal_hook::consts::SIGWINCH;
use signal_hook::iterator::Signals;

use crate::app::{Ctx, connect};
use crate::args::{GlobalOpts, usage};

pub const USAGE: &str = "capi run attach <run>   (Ctrl+] detaches; the agent keeps running)";

/// Ctrl+]: telnet's escape, rarely bound by agents, and never sent to the pty.
pub const DETACH_BYTE: u8 = 0x1d;

/// Leave the alternate screen and reset modes the agent may have turned on (mouse, paste, cursor).
const RESTORE: &str =
    "\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1006l\x1b[?2004l\x1b[?25h\x1b[0m\x1b[?1049l";

#[derive(Debug)]
pub enum Input {
    Bytes(Vec<u8>),
    Resize,
    Eof,
    /// Tagged with the attach it came from, so a late frame of an old run is dropped.
    Term(u64, TermEvent),
}

/// How one attach ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum End {
    Detached,
    Ended {
        state: String,
        exit_code: Option<i64>,
    },
    Eof,
    Error(String),
}

/// This process's terminal in raw mode, with keys, size changes and terminal frames merged into one
/// stream. Restores the terminal when dropped.
#[derive(Debug)]
pub struct Tty {
    tx: Sender<Input>,
    rx: Receiver<Input>,
    attach_seq: u64,
}

impl Tty {
    pub fn open() -> Result<Self, CaptainError> {
        if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
            return Err(usage("this command needs an interactive terminal")
                .with_hint("use `capi run screen <run>` to read a screen from a script"));
        }
        terminal::enable_raw_mode()
            .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("raw mode: {e}")))?;
        let mut out = std::io::stdout();
        let _ = out.write_all(b"\x1b[?1049h\x1b[H\x1b[2J");
        let _ = out.flush();
        let (tx, rx) = mpsc::channel();
        let key_tx = tx.clone();
        let _ = thread::Builder::new().name("stdin".into()).spawn(move || {
            let mut stdin = std::io::stdin();
            let mut buf = [0u8; 4096];
            loop {
                match stdin.read(&mut buf) {
                    Ok(0) | Err(_) => {
                        let _ = key_tx.send(Input::Eof);
                        return;
                    }
                    Ok(n) => {
                        if key_tx.send(Input::Bytes(buf[..n].to_vec())).is_err() {
                            return;
                        }
                    }
                }
            }
        });
        if let Ok(mut signals) = Signals::new([SIGWINCH]) {
            let winch_tx = tx.clone();
            let _ = thread::Builder::new().name("winch".into()).spawn(move || {
                for _ in signals.forever() {
                    if winch_tx.send(Input::Resize).is_err() {
                        return;
                    }
                }
            });
        }
        Ok(Self {
            tx,
            rx,
            attach_seq: 0,
        })
    }

    /// Show a line of text in place of a terminal (between runs, while waiting).
    pub fn message(text: &str) {
        let mut out = std::io::stdout();
        let _ = write!(out, "\x1b[H\x1b[2J\x1b[2m{text}\x1b[0m");
        let _ = out.flush();
    }

    /// Wait up to `d`, swallowing keys; false once input has closed.
    #[must_use]
    pub fn idle(&self, d: Duration) -> bool {
        !matches!(self.rx.recv_timeout(d), Ok(Input::Eof))
    }

    /// Relay one run until it ends, the person detaches (`detach`), or input closes.
    /// `first_key` runs once, before the first keystroke goes to the run.
    pub fn relay(
        &mut self,
        opts: &ClientOptions,
        run_id: &str,
        detach: Option<u8>,
        first_key: &mut dyn FnMut(),
    ) -> Result<End, CaptainError> {
        let (cols, rows) = terminal::size().unwrap_or((80, 24));
        let (term, events) = TerminalConnection::attach(opts, run_id, cols, rows)?;
        self.attach_seq += 1;
        let seq = self.attach_seq;
        let tx = self.tx.clone();
        let _ = thread::Builder::new().name("term".into()).spawn(move || {
            for ev in events {
                if tx.send(Input::Term(seq, ev)).is_err() {
                    return;
                }
            }
        });
        let mut out = std::io::stdout();
        let mut typed = false;
        let end = loop {
            let Ok(input) = self.rx.recv() else {
                break End::Eof;
            };
            match input {
                Input::Term(s, _) if s != seq => {}
                Input::Term(_, TermEvent::Snapshot { data, .. }) => {
                    let _ = out.write_all(b"\x1b[H\x1b[2J\x1b[3J");
                    let _ = out.write_all(&data);
                    let _ = out.flush();
                }
                Input::Term(_, TermEvent::Output(bytes)) => {
                    let _ = out.write_all(&bytes);
                    let _ = out.flush();
                }
                Input::Term(_, TermEvent::Ended { state, exit_code }) => {
                    break End::Ended { state, exit_code };
                }
                Input::Term(_, TermEvent::Error(m)) => break End::Error(m),
                Input::Bytes(b) => {
                    if !typed {
                        typed = true;
                        first_key();
                    }
                    if let Some(at) = detach.and_then(|d| b.iter().position(|x| *x == d)) {
                        if at > 0 {
                            term.input(&b[..at]);
                        }
                        break End::Detached;
                    }
                    term.input(&b);
                }
                Input::Resize => {
                    if let Ok((c, r)) = terminal::size() {
                        term.resize(c, r);
                    }
                }
                Input::Eof => break End::Eof,
            }
        };
        term.close();
        Ok(end)
    }
}

impl Drop for Tty {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let mut out = std::io::stdout();
        let _ = out.write_all(RESTORE.as_bytes());
        let _ = out.flush();
    }
}

/// A short or full run id → the full id (the attach frame takes only full ids).
pub fn resolve_run(env: &Env, reference: &str) -> Result<String, CaptainError> {
    let conn = connect(env)?;
    let got = conn.call(
        "run.get",
        &json!({"id": reference}),
        &CallOptions::default(),
    )?;
    got.get("run")
        .and_then(|r| r.get("id"))
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| CaptainError::new(ErrorCode::Internal, "run.get returned no id"))
}

pub fn run(args: &[String], ctx: &mut Ctx<'_>, _g: &GlobalOpts) -> Result<i32, CaptainError> {
    let Some(reference) = args.iter().find(|a| !a.starts_with('-')) else {
        return Err(usage("which run?").with_hint(format!("usage: {USAGE}")));
    };
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        return Err(usage("capi run attach needs an interactive terminal")
            .with_hint("use `capi run screen <run>` to read the screen from a script"));
    }
    let run_id = resolve_run(&ctx.env, reference)?;
    let opts = ClientOptions::from_env(&ctx.env)?;
    let mut tty = Tty::open()?;
    let end = tty.relay(&opts, &run_id, Some(DETACH_BYTE), &mut || {})?;
    drop(tty);
    let (code, message) = match end {
        End::Detached => (
            0,
            format!("detached from {reference}; the agent keeps running"),
        ),
        End::Eof => (0, format!("detached from {reference}")),
        End::Ended { state, exit_code } => {
            let exit = exit_code.map_or(String::new(), |c| format!(", exit {c}"));
            (0, format!("run {reference} ended ({state}{exit})"))
        }
        End::Error(m) => (1, format!("capi run attach: {m}")),
    };
    let _ = writeln!(ctx.err, "{message}");
    Ok(code)
}
