//! `capi run attach <run>`: the run's pty in this terminal, raw passthrough (TECH_DESIGN §7.8).
//! Every byte goes to the agent except Ctrl+], which detaches. Inside the mux this is what an agent
//! pane runs, so the pane shows exactly what the agent shows.

use std::io::{IsTerminal, Read, Write};
use std::sync::mpsc;
use std::thread;

use captain_client::{CallOptions, ClientOptions, TermEvent, TerminalConnection};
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

enum Input {
    Bytes(Vec<u8>),
    Resize,
    Eof,
    Term(TermEvent),
}

struct RawMode;

impl Drop for RawMode {
    fn drop(&mut self) {
        let _ = terminal::disable_raw_mode();
        let mut out = std::io::stdout();
        let _ = out.write_all(RESTORE.as_bytes());
        let _ = out.flush();
    }
}

pub fn run(args: &[String], ctx: &mut Ctx<'_>, _g: &GlobalOpts) -> Result<i32, CaptainError> {
    let Some(reference) = args.iter().find(|a| !a.starts_with('-')) else {
        return Err(usage("which run?").with_hint(format!("usage: {USAGE}")));
    };
    if !(std::io::stdin().is_terminal() && std::io::stdout().is_terminal()) {
        return Err(usage("capi run attach needs an interactive terminal")
            .with_hint("use `capi run screen <run>` to read the screen from a script"));
    }
    // The attach frame takes a full id; resolve short ids and refuse unknown runs clearly.
    let run_id = {
        let conn = connect(&ctx.env)?;
        let got = conn.call(
            "run.get",
            &json!({"id": reference}),
            &CallOptions::default(),
        )?;
        got.get("run")
            .and_then(|r| r.get("id"))
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| CaptainError::new(ErrorCode::Internal, "run.get returned no id"))?
    };
    let (cols, rows) = terminal::size().unwrap_or((80, 24));
    let (term, events) =
        TerminalConnection::attach(&ClientOptions::from_env(&ctx.env)?, &run_id, cols, rows)?;

    let mut out = std::io::stdout();
    let _ = out.write_all(b"\x1b[?1049h\x1b[H\x1b[2J");
    let _ = out.flush();
    terminal::enable_raw_mode()
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("raw mode: {e}")))?;
    let raw = RawMode;

    let rx = spawn_inputs(events);

    let (code, message) = loop {
        let Ok(input) = rx.recv() else {
            break (1, "capi run attach: lost the terminal".to_owned());
        };
        match input {
            Input::Term(TermEvent::Snapshot { data, .. }) => {
                let _ = out.write_all(b"\x1b[H\x1b[2J\x1b[3J");
                let _ = out.write_all(&data);
                let _ = out.flush();
            }
            Input::Term(TermEvent::Output(bytes)) => {
                let _ = out.write_all(&bytes);
                let _ = out.flush();
            }
            Input::Term(TermEvent::Ended { state, exit_code }) => {
                let exit = exit_code.map_or(String::new(), |c| format!(", exit {c}"));
                break (0, format!("run {reference} ended ({state}{exit})"));
            }
            Input::Term(TermEvent::Error(m)) => break (1, format!("capi run attach: {m}")),
            Input::Bytes(b) => {
                if let Some(at) = b.iter().position(|x| *x == DETACH_BYTE) {
                    if at > 0 {
                        term.input(&b[..at]);
                    }
                    break (
                        0,
                        format!("detached from {reference}; the agent keeps running"),
                    );
                }
                term.input(&b);
            }
            Input::Resize => {
                if let Ok((c, r)) = terminal::size() {
                    term.resize(c, r);
                }
            }
            Input::Eof => break (0, format!("detached from {reference}")),
        }
    };
    term.close();
    drop(raw);
    let _ = writeln!(ctx.err, "{message}");
    Ok(code)
}

/// Keys, window size changes and terminal frames, merged into one stream so the loop can block.
fn spawn_inputs(events: mpsc::Receiver<TermEvent>) -> mpsc::Receiver<Input> {
    let (tx, rx) = mpsc::channel::<Input>();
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
    let term_tx = tx.clone();
    let _ = thread::Builder::new().name("term".into()).spawn(move || {
        for ev in events {
            if term_tx.send(Input::Term(ev)).is_err() {
                return;
            }
        }
    });
    if let Ok(mut signals) = Signals::new([SIGWINCH]) {
        let _ = thread::Builder::new().name("winch".into()).spawn(move || {
            for _ in signals.forever() {
                if tx.send(Input::Resize).is_err() {
                    return;
                }
            }
        });
    }
    rx
}
