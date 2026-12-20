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
    /// What the pane should show changed (another node was selected): stop relaying this run.
    Retarget,
}

/// What came while a line was typed in place of a terminal ([`Tty::typed`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Typed {
    Quiet,
    Changed,
    /// Enter: the line as typed.
    Line(String),
    Retarget,
    Eof,
}

/// Applies raw key bytes to a one-line editor. Escape sequences (arrows, focus reports) are
/// dropped whole; Enter ends the line, and what was pasted after it is dropped too.
#[must_use]
pub fn edit_line(line: &mut String, bytes: &[u8]) -> Typed {
    if bytes.first() == Some(&0x1b) {
        return Typed::Quiet;
    }
    for c in String::from_utf8_lossy(bytes).chars() {
        match c {
            '\r' | '\n' => return Typed::Line(std::mem::take(line)),
            '\x7f' | '\x08' => {
                line.pop();
            }
            '\x15' => line.clear(),
            c if !c.is_control() => line.push(c),
            _ => {}
        }
    }
    Typed::Changed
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
    /// The pane was pointed somewhere else.
    Retarget,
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
        // The main screen, not the alternate one: an agent on the main screen (Claude Code's
        // classic renderer) keeps its transcript in this terminal's scrollback, and a terminal
        // (capi-mux included) turns the wheel into arrow keys on an alternate screen whose
        // program did not ask for the mouse, so the wheel walked Claude's input history instead
        // of scrolling. An agent that wants the alternate screen switches to it itself.
        let _ = out.write_all(b"\x1b[H\x1b[2J");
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

    /// Lets another thread send [`Input::Retarget`].
    #[must_use]
    pub fn sender(&self) -> Sender<Input> {
        self.tx.clone()
    }

    /// Show a line of text in place of a terminal (between runs, while waiting).
    pub fn message(text: &str) {
        let mut out = std::io::stdout();
        let _ = write!(out, "\x1b[H\x1b[2J\x1b[2m{text}\x1b[0m");
        let _ = out.flush();
    }

    /// Wait up to `d` for typing in place of a terminal, editing `line` with what was typed.
    #[must_use]
    pub fn typed(&self, d: Duration, line: &mut String) -> Typed {
        match self.rx.recv_timeout(d) {
            Ok(Input::Eof) => Typed::Eof,
            Ok(Input::Retarget) => Typed::Retarget,
            Ok(Input::Bytes(b)) => edit_line(line, &b),
            _ => Typed::Quiet,
        }
    }

    /// Wait up to `d` for the next input, for a view that reads keys itself (a replay's arrows).
    /// `None` when nothing came; a closed channel reads as [`Input::Eof`].
    #[must_use]
    pub fn next(&self, d: Duration) -> Option<Input> {
        match self.rx.recv_timeout(d) {
            Ok(i) => Some(i),
            Err(mpsc::RecvTimeoutError::Timeout) => None,
            Err(mpsc::RecvTimeoutError::Disconnected) => Some(Input::Eof),
        }
    }

    /// Wait up to `d`, swallowing keys; false once input has closed.
    #[must_use]
    pub fn idle(&self, d: Duration) -> bool {
        !matches!(self.rx.recv_timeout(d), Ok(Input::Eof))
    }

    /// Relay one run until it ends, the person detaches (`detach`), or input closes. `keys` hears
    /// what the person does before any of it reaches the run.
    ///
    /// With `focus` on, this terminal is asked for focus reports (DECSET 1004, which the mux
    /// sends): they go to `keys` as [`Heard::FocusIn`] / [`Heard::FocusOut`], and on to the run only
    /// if the run asked for them too, since a shell that did not would print them.
    pub fn relay(
        &mut self,
        opts: &ClientOptions,
        run_id: &str,
        detach: Option<u8>,
        focus: bool,
        keys: &mut dyn FnMut(Heard),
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
        let mut run_wants_focus = false;
        // Where the run's output stream is, across chunks: a write of ours in the middle of one
        // of its escape sequences would cut it and draw the tail as text.
        let mut esc = EscState::default();
        // The run turned focus reports off: turn them back on at the next point between
        // sequences, since this pane needs them to know when the person comes and goes.
        let mut reassert = false;
        let mut show = |out: &mut std::io::Stdout, bytes: &[u8], run_wants_focus: &mut bool| {
            let _ = out.write_all(bytes);
            if focus {
                if let Some(on) = focus_mode(bytes) {
                    *run_wants_focus = on;
                    reassert |= !on;
                }
                esc.feed(bytes);
                if reassert && esc.ground() {
                    let _ = out.write_all(FOCUS_ON);
                    reassert = false;
                }
            }
            let _ = out.flush();
        };
        if focus {
            let _ = out.write_all(FOCUS_ON);
            let _ = out.flush();
        }
        let end = loop {
            let Ok(input) = self.rx.recv() else {
                break End::Eof;
            };
            match input {
                Input::Term(s, _) if s != seq => {}
                Input::Term(_, TermEvent::Snapshot { data, .. }) => {
                    let _ = out.write_all(b"\x1b[H\x1b[2J\x1b[3J");
                    show(&mut out, &data, &mut run_wants_focus);
                }
                Input::Term(_, TermEvent::Output(bytes)) => {
                    show(&mut out, &bytes, &mut run_wants_focus);
                }
                Input::Term(_, TermEvent::Ended { state, exit_code }) => {
                    break End::Ended { state, exit_code };
                }
                Input::Term(_, TermEvent::Error(m)) => break End::Error(m),
                Input::Bytes(b) => {
                    // Only keys count as typing: a focus report the run also asked for is
                    // passed on, but leaving the pane must not read as coming back (#250).
                    let (b, typed) = if focus {
                        let (rest, heard) = split_focus(&b);
                        for h in heard {
                            keys(h);
                        }
                        let typed = !rest.is_empty() && !only_terminal_replies(&rest);
                        (if run_wants_focus { b } else { rest }, typed)
                    } else {
                        let typed = !b.is_empty() && !only_terminal_replies(&b);
                        (b, typed)
                    };
                    if b.is_empty() {
                        continue;
                    }
                    if typed {
                        keys(Heard::Typed);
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
                Input::Retarget => break End::Retarget,
            }
        };
        term.close();
        if focus {
            let _ = out.write_all(b"\x1b[?1004l");
            let _ = out.flush();
        }
        Ok(end)
    }
}

const FOCUS_ON: &[u8] = b"\x1b[?1004h";

/// Just enough of a VT parser to tell whether a byte stream sits between escape sequences.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum EscState {
    #[default]
    Ground,
    /// After ESC.
    Esc,
    /// After ESC and an intermediate byte (`ESC ( B`, `ESC # 8`).
    EscInter,
    /// In a CSI (`ESC [` … final byte).
    Csi,
    /// In a string (OSC, DCS, APC, PM, SOS) until BEL or ST.
    Str,
    /// ESC inside a string: `\` ends it (ST).
    StrEsc,
}

impl EscState {
    pub fn feed(&mut self, bytes: &[u8]) {
        for &b in bytes {
            *self = match (*self, b) {
                (Self::Str, 0x07) | (Self::StrEsc, b'\\') => Self::Ground,
                (Self::Str, 0x1b) => Self::StrEsc,
                (Self::Str | Self::StrEsc, _) | (Self::Esc, b']' | b'P' | b'_' | b'^' | b'X') => {
                    Self::Str
                }
                (_, 0x1b) => Self::Esc,
                // CAN and SUB abort a sequence.
                (_, 0x18 | 0x1a) => Self::Ground,
                (Self::Esc, b'[') => Self::Csi,
                (Self::Esc | Self::EscInter, 0x20..=0x2f) => Self::EscInter,
                (Self::Csi, 0x40..=0x7e) | (Self::Esc | Self::EscInter, 0x30..=0x7e) => {
                    Self::Ground
                }
                (Self::Csi, _) => Self::Csi,
                (state, _) => state,
            };
        }
    }

    #[must_use]
    pub fn ground(self) -> bool {
        self == Self::Ground
    }
}

/// What the person did, as a relay hears it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Heard {
    /// Keys (or a paste, or a mouse report) on their way to the run.
    Typed,
    FocusIn,
    FocusOut,
}

/// Focus reports taken out of a chunk of input, in order. The mux writes each report whole, so
/// one is never split across reads.
#[must_use]
pub fn split_focus(b: &[u8]) -> (Vec<u8>, Vec<Heard>) {
    let mut rest = Vec::with_capacity(b.len());
    let mut heard = Vec::new();
    let mut i = 0;
    while i < b.len() {
        match b.get(i..i + 3) {
            Some(b"\x1b[I") => {
                heard.push(Heard::FocusIn);
                i += 3;
            }
            Some(b"\x1b[O") => {
                heard.push(Heard::FocusOut);
                i += 3;
            }
            _ => {
                rest.push(b[i]);
                i += 1;
            }
        }
    }
    (rest, heard)
}

/// Whether `b` is only the terminal answering the program's own queries: device attributes
/// (`ESC[?6c`, `ESC[>0;1c`), cursor and status reports (`…R`, `…n`), mode and keyboard-flag reports
/// (`…$y`, `ESC[?0u`), window reports (`…t`), colour answers (OSC) and XTVERSION (DCS). The mux
/// writes these on the pane's input; they are not the person typing (#345: counting them took a
/// run over as it started, with the person on the page).
#[must_use]
pub fn only_terminal_replies(b: &[u8]) -> bool {
    let mut i = 0;
    while i < b.len() {
        let Some(n) = reply_len(&b[i..]) else {
            return false;
        };
        i += n;
    }
    true
}

fn reply_len(b: &[u8]) -> Option<usize> {
    match b {
        [0x1b, b'[', rest @ ..] => {
            let end = rest.iter().position(|c| (0x40..=0x7e).contains(c))?;
            let params = &rest[..end];
            let ok = match rest[end] {
                b'c' => matches!(params.first(), Some(b'?' | b'>')),
                b'u' => params.first() == Some(&b'?'),
                b'y' => params.ends_with(b"$"),
                b'R' | b'n' | b't' => params.iter().all(|c| c.is_ascii_digit() || *c == b';'),
                _ => false,
            };
            ok.then_some(end + 3)
        }
        [0x1b, b']' | b'P', rest @ ..] => {
            let bel = rest.iter().position(|c| *c == 0x07).map(|p| p + 3);
            let st = rest.windows(2).position(|w| w == b"\x1b\\").map(|p| p + 4);
            match (bel, st) {
                (Some(a), Some(c)) => Some(a.min(c)),
                (a, c) => a.or(c),
            }
        }
        _ => None,
    }
}

/// The last DECSET/DECRST 1004 in a chunk of output: whether the program wants focus reports.
#[must_use]
pub fn focus_mode(b: &[u8]) -> Option<bool> {
    let last = |pat: &[u8]| b.windows(pat.len()).rposition(|w| w == pat);
    match (last(b"\x1b[?1004h"), last(b"\x1b[?1004l")) {
        (Some(on), Some(off)) => Some(on > off),
        (Some(_), None) => Some(true),
        (None, Some(_)) => Some(false),
        (None, None) => None,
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
    let end = tty.relay(&opts, &run_id, Some(DETACH_BYTE), false, &mut |_| {})?;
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
        End::Retarget => (0, String::new()),
    };
    let _ = writeln!(ctx.err, "{message}");
    Ok(code)
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_sequence_split_across_chunks_is_not_cut() {
        use super::EscState;
        let mut e = EscState::default();
        e.feed(b"text \x1b[");
        assert!(!e.ground(), "mid CSI: nothing of ours may go in here");
        e.feed(b"1B more");
        assert!(e.ground());
        e.feed(b"\x1b]0;title");
        assert!(!e.ground());
        e.feed(b"\x07");
        assert!(e.ground());
        e.feed(b"\x1b]8;;u\x1b");
        assert!(!e.ground());
        e.feed(b"\\x");
        assert!(e.ground());
        e.feed(b"\x1b(");
        assert!(!e.ground());
        e.feed(b"B");
        assert!(e.ground());
        e.feed(b"\x1b");
        assert!(!e.ground());
        e.feed(b"7");
        assert!(e.ground());
    }

    #[test]
    fn a_line_is_typed_edited_and_sent() {
        use super::{Typed, edit_line};
        let mut l = String::new();
        assert_eq!(edit_line(&mut l, "先写测试x".as_bytes()), Typed::Changed);
        assert_eq!(edit_line(&mut l, b"\x7f"), Typed::Changed);
        assert_eq!(edit_line(&mut l, b"\x1b[I"), Typed::Quiet);
        assert_eq!(l, "先写测试");
        assert_eq!(edit_line(&mut l, b"\r"), Typed::Line("先写测试".into()));
        assert!(l.is_empty());
        let _ = edit_line(&mut l, b"abc\x15d");
        assert_eq!(l, "d");
    }

    use super::*;

    #[test]
    fn focus_reports_are_taken_out_of_input() {
        let (rest, heard) = split_focus(b"a\x1b[Ob\x1b[Ic\x1b[A");
        assert_eq!(rest, b"abc\x1b[A");
        assert_eq!(heard, [Heard::FocusOut, Heard::FocusIn]);
    }

    #[test]
    fn the_last_focus_mode_wins() {
        assert_eq!(focus_mode(b"x\x1b[?1004hy"), Some(true));
        assert_eq!(focus_mode(b"\x1b[?1004h..\x1b[?1004l"), Some(false));
        assert_eq!(focus_mode(b"\x1b[?1004l..\x1b[?1004h"), Some(true));
        assert_eq!(focus_mode(b"plain"), None);
    }

    #[test]
    fn terminal_answers_are_not_typing() {
        use super::only_terminal_replies as r;
        assert!(r(b"\x1b[?6c\x1b[>0;10;1c\x1b[?0u"));
        assert!(r(b"\x1b[12;40R\x1b[0n\x1b[?2004;1$y\x1b[8;30;100t"));
        assert!(r(
            b"\x1b]11;rgb:0000/0000/0000\x1b\\\x1bP>|capi-mux\x1b\\\x1b]10;rgb:ffff/ffff/ffff\x07"
        ));
        assert!(!r(b"hi"));
        assert!(!r(b"\x1b[A"));
        assert!(!r(b"\x1b[97u"));
        assert!(!r(b"\x1b[?6cx"));
        assert!(!r(b"\x1b]11;rgb:0"));
    }
}
