//! A terminal connection (TECH_DESIGN §9.1): `hello` (mode=terminal) and `attach`, then binary frames.
//! Used by `capi run attach`, which is also what an agent pane runs inside the mux.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use captain_protocol::frame::{FrameDecoder, encode_frame};
use captain_protocol::terminal::{
    TerminalFrameDecoder, TerminalFrameType, encode_credit, encode_resize, encode_terminal_frame,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use crate::control::{ClientOptions, error_of, handshake, open_socket, read_some};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TermEvent {
    /// A fresh screen: write `data` to a cleared terminal of `cols` × `rows`.
    Snapshot {
        data: Vec<u8>,
        cols: u16,
        rows: u16,
    },
    Output(Vec<u8>),
    Ended {
        state: String,
        exit_code: Option<i64>,
    },
    /// The connection is unusable; the message says why.
    Error(String),
}

struct State {
    writer: Option<UnixStream>,
    size: (u16, u16),
    /// Credit flow control's window (protocol 1.26.0): `None` is unmetered.
    credit: Option<u32>,
    closed: bool,
}

/// One attached run. Events arrive on the receiver `attach` returns; on `lagged` it re-attaches by
/// itself for a fresh snapshot.
#[derive(Debug)]
pub struct TerminalConnection {
    state: Arc<Mutex<State>>,
}

impl std::fmt::Debug for State {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("State")
            .field("size", &self.size)
            .field("closed", &self.closed)
            .finish_non_exhaustive()
    }
}

fn lock(m: &Mutex<State>) -> std::sync::MutexGuard<'_, State> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

impl TerminalConnection {
    /// `run_id` must be a full id: the attach frame does not resolve short ones.
    pub fn attach(
        opts: &ClientOptions,
        run_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(Self, Receiver<TermEvent>), CaptainError> {
        Self::attach_metered(opts, run_id, cols, rows, None)
    }

    /// Like `attach`, with credit flow control: the daemon sends at most `credit` bytes ahead of
    /// what the caller has [`grant`](Self::grant)ed back, and a caller that fell behind gets a
    /// fresh `Snapshot` instead of the backlog. For a client that parses slower than it reads.
    pub fn attach_metered(
        opts: &ClientOptions,
        run_id: &str,
        cols: u16,
        rows: u16,
        credit: Option<u32>,
    ) -> Result<(Self, Receiver<TermEvent>), CaptainError> {
        let (tx, rx) = mpsc::channel();
        let state = Arc::new(Mutex::new(State {
            writer: None,
            size: (cols, rows),
            credit,
            closed: false,
        }));
        let reader = connect_once(opts, run_id, &state)?;
        spawn_reader(
            opts.clone(),
            run_id.to_owned(),
            Arc::clone(&state),
            tx,
            reader,
        )?;
        Ok((Self { state }, rx))
    }

    pub fn input(&self, bytes: &[u8]) {
        self.write(&encode_terminal_frame(TerminalFrameType::Input, bytes));
    }

    /// Bytes of `Output`, or of a `Snapshot`'s `data`, the caller has finished with. A no-op on
    /// an unmetered connection. After a re-attach (`lagged`) the daemon starts from a full window
    /// again, so a grant for the old connection's bytes overshoots once, by at most a window.
    pub fn grant(&self, bytes: usize) {
        if lock(&self.state).credit.is_none() || bytes == 0 {
            return;
        }
        let bytes = u32::try_from(bytes).unwrap_or(u32::MAX);
        self.write(&Ok(encode_credit(bytes)));
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        lock(&self.state).size = (cols, rows);
        self.write(&Ok(encode_resize(cols, rows)));
    }

    fn write(&self, frame: &Result<Vec<u8>, CaptainError>) {
        if let (Ok(bytes), Some(w)) = (frame, lock(&self.state).writer.as_mut()) {
            let _ = w.write_all(bytes);
        }
    }

    /// Detach cleanly; the run keeps going.
    pub fn close(&self) {
        let mut st = lock(&self.state);
        st.closed = true;
        if let Some(mut w) = st.writer.take() {
            if let Ok(f) = encode_terminal_frame(TerminalFrameType::Detach, &[]) {
                let _ = w.write_all(&f);
            }
            let _ = w.shutdown(std::net::Shutdown::Both);
        }
    }
}

impl Drop for TerminalConnection {
    fn drop(&mut self) {
        self.close();
    }
}

/// Connect, say hello and attach; returns the read half plus the bytes that followed `welcome`.
fn connect_once(
    opts: &ClientOptions,
    run_id: &str,
    state: &Arc<Mutex<State>>,
) -> Result<(UnixStream, Vec<u8>), CaptainError> {
    let mut stream = open_socket(opts)?;
    let (size, credit) = {
        let st = lock(state);
        (st.size, st.credit)
    };
    let mut attach = json!({"t": "attach", "runId": run_id, "cols": size.0, "rows": size.1});
    if let Some(c) = credit {
        attach["credit"] = json!(c);
    }
    let mut out = encode_frame(&opts.hello("terminal"))?;
    out.extend(encode_frame(&attach)?);
    stream
        .write_all(&out)
        .map_err(|_| CaptainError::new(ErrorCode::DaemonUnavailable, "lost the connection"))?;
    let mut decoder = FrameDecoder::default();
    handshake(&mut stream, &mut decoder)?;
    // macOS refuses setsockopt (EINVAL) once the daemon has closed its end, which it does right
    // after refusing an attach (an ended run): the refusal is already in `rest`, so read on.
    let _ = stream.set_read_timeout(None);
    let writer = stream
        .try_clone()
        .map_err(|_| CaptainError::new(ErrorCode::Internal, "cannot clone the socket"))?;
    lock(state).writer = Some(writer);
    Ok((stream, decoder.take_rest()))
}

fn spawn_reader(
    opts: ClientOptions,
    run_id: String,
    state: Arc<Mutex<State>>,
    tx: Sender<TermEvent>,
    first: (UnixStream, Vec<u8>),
) -> Result<(), CaptainError> {
    thread::Builder::new()
        .name("terminal-reader".into())
        .spawn(move || {
            let mut conn = first;
            loop {
                match read_attached(conn, &tx) {
                    Ok(Next::Done) => return,
                    Ok(Next::Lost) => {
                        // A daemon restart closes every attach without an `ended` frame: say so,
                        // or the pane keeps taking keys into a dead socket.
                        if !lock(&state).closed {
                            let _ = tx.send(TermEvent::Error("captaind 断开了".to_owned()));
                        }
                        return;
                    }
                    Ok(Next::Reattach) => {}
                    Err(message) => {
                        if !lock(&state).closed {
                            let _ = tx.send(TermEvent::Error(message));
                        }
                        return;
                    }
                }
                if lock(&state).closed {
                    return;
                }
                conn = match connect_once(&opts, &run_id, &state) {
                    Ok(c) => c,
                    Err(e) => {
                        let _ = tx.send(TermEvent::Error(e.body.message));
                        return;
                    }
                };
            }
        })
        .map(|_| ())
        .map_err(|_| CaptainError::new(ErrorCode::Internal, "cannot start reader thread"))
}

enum Next {
    /// The run ended and the daemon closed the attach.
    Done,
    /// The connection closed before the run ended.
    Lost,
    Reattach,
}

/// After `welcome`, a refused attach comes back as one JSON frame (its length's first byte is 0,
/// which no terminal frame type is); anything else is binary terminal frames.
fn read_attached(
    (mut stream, mut pending): (UnixStream, Vec<u8>),
    tx: &Sender<TermEvent>,
) -> Result<Next, String> {
    let mut frames = TerminalFrameDecoder::default();
    let mut decided = false;
    let mut ended = false;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        if !decided && !pending.is_empty() {
            if pending[0] == 0 {
                let mut d = FrameDecoder::default();
                d.feed(&pending);
                match d.next_message() {
                    Ok(Some(m)) => return Err(error_of(m.get("error")).body.message),
                    Ok(None) => {}
                    Err(_) => return Err("bad frame from the daemon".into()),
                }
            } else {
                decided = true;
            }
        }
        if decided && !pending.is_empty() {
            let got = frames
                .push(&std::mem::take(&mut pending))
                .map_err(|_| "bad frame from the daemon".to_owned())?;
            for f in got {
                match f.kind {
                    TerminalFrameType::Snapshot => {
                        let (data, cols, rows) = decode_snapshot(&f.payload)?;
                        let _ = tx.send(TermEvent::Snapshot { data, cols, rows });
                    }
                    TerminalFrameType::Output => {
                        let _ = tx.send(TermEvent::Output(f.payload));
                    }
                    TerminalFrameType::Lagged => return Ok(Next::Reattach),
                    TerminalFrameType::Ended => {
                        let (state, exit_code) = parse_ended(&f.payload);
                        ended = true;
                        let _ = tx.send(TermEvent::Ended { state, exit_code });
                    }
                    TerminalFrameType::Detach
                    | TerminalFrameType::Input
                    | TerminalFrameType::Resize
                    | TerminalFrameType::Credit => {}
                }
            }
        }
        match read_some(&mut stream, &mut buf) {
            Ok(0) | Err(_) if ended => return Ok(Next::Done),
            Ok(0) | Err(_) => return Ok(Next::Lost),
            Ok(n) => pending.extend_from_slice(&buf[..n]),
        }
    }
}

/// Snapshot payload: `[header len u32 BE][header JSON {cols, rows, seq}][ANSI bytes]`.
fn decode_snapshot(payload: &[u8]) -> Result<(Vec<u8>, u16, u16), String> {
    let bad = || "bad snapshot from the daemon".to_owned();
    let len = payload
        .get(..4)
        .map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize)
        .ok_or_else(bad)?;
    let header: Value = payload
        .get(4..4 + len)
        .and_then(|h| serde_json::from_slice(h).ok())
        .ok_or_else(bad)?;
    let dim = |k: &str| {
        header
            .get(k)
            .and_then(Value::as_u64)
            .and_then(|v| u16::try_from(v).ok())
            .ok_or_else(bad)
    };
    let data = payload.get(4 + len..).ok_or_else(bad)?.to_vec();
    Ok((data, dim("cols")?, dim("rows")?))
}

fn parse_ended(payload: &[u8]) -> (String, Option<i64>) {
    let v: Value = serde_json::from_slice(payload).unwrap_or(Value::Null);
    (
        v.get("state")
            .and_then(Value::as_str)
            .unwrap_or("exited")
            .to_owned(),
        v.get("exitCode").and_then(Value::as_i64),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_payload_decodes() {
        let header = br#"{"cols":80,"rows":24,"seq":3}"#;
        let mut p = u32::try_from(header.len()).unwrap().to_be_bytes().to_vec();
        p.extend_from_slice(header);
        p.extend_from_slice("中文".as_bytes());
        assert_eq!(
            decode_snapshot(&p).unwrap(),
            ("中文".as_bytes().to_vec(), 80, 24)
        );
        assert!(decode_snapshot(&p[..6]).is_err());
    }

    #[test]
    fn unreadable_ended_still_means_ended() {
        assert_eq!(parse_ended(b"nope"), ("exited".into(), None));
        assert_eq!(
            parse_ended(br#"{"state":"killed","exitCode":137}"#),
            ("killed".into(), Some(137))
        );
    }
}
