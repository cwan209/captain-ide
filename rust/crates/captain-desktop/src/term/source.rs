//! Where a pane's bytes come from: a daemon run (attach, the product path), or a local program on
//! our own pty (`--local`, for render and flood tests without a daemon). Both deliver
//! `captain_client::TermEvent`s on a channel, so the pane does not care which.

use std::io::Read;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, PoisonError};

use super::holder::{self, Cmd};
use std::thread;

use captain_client::{ClientOptions, TermEvent, TerminalConnection};
use captain_mux::pty::{Env, Pty, PtySpec};

/// How far the daemon may run ahead of what the pane has parsed (protocol 1.26.0 credit). A
/// flooding pane parses ~10 MB/s, so this is ~25 ms of work; past it the daemon drops output and
/// sends the latest screen once the pane catches up.
pub const CREDIT_WINDOW: u32 = 256 * 1024;

#[derive(Debug)]
pub enum Source {
    Run {
        id: String,
        conn: Arc<TerminalConnection>,
        /// Takes the run over before keys go to it (`holder.rs`); `None` for a run the daemon
        /// passes keys to directly (Captain's own terminal).
        hold: Option<Sender<Cmd>>,
        /// To attach again after the daemon restarts (`reconnect.rs`).
        opts: ClientOptions,
    },
    Local {
        pty: Arc<Mutex<Pty>>,
    },
    /// No program: the owner feeds output with `TermPane::feed` (a recorded run's replay, tests).
    /// Keys go to `typed` when there is one (tests of what a key sends); resizes go nowhere.
    Fed {
        typed: Option<Arc<Mutex<Vec<u8>>>>,
    },
}

impl Source {
    /// Attaches an agent's run. `run_id` must be a full id. The person's first key takes the run
    /// over; leaving the pane hands it back.
    pub fn attach(
        opts: &ClientOptions,
        run_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(Self, Receiver<TermEvent>), String> {
        Self::attach_run(opts, run_id, cols, rows, true)
    }

    /// Attaches Captain's own terminal, whose keys the daemon takes without a take-over (a
    /// take-over would hold every agent message while the cursor sits in the pane).
    pub fn attach_direct(
        opts: &ClientOptions,
        run_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(Self, Receiver<TermEvent>), String> {
        Self::attach_run(opts, run_id, cols, rows, false)
    }

    pub(crate) fn attach_run(
        opts: &ClientOptions,
        run_id: &str,
        cols: u16,
        rows: u16,
        take_over: bool,
    ) -> Result<(Self, Receiver<TermEvent>), String> {
        let (conn, rx) =
            TerminalConnection::attach_metered(opts, run_id, cols, rows, Some(CREDIT_WINDOW))
                .map_err(|e| format!("{run_id}: {}", e.body.message))?;
        let conn = Arc::new(conn);
        let hold =
            take_over.then(|| holder::spawn(opts.clone(), run_id.to_owned(), Arc::clone(&conn)));
        Ok((
            Self::Run {
                id: run_id.to_owned(),
                conn,
                hold,
                opts: opts.clone(),
            },
            rx,
        ))
    }

    /// Runs `argv` on a pty of our own.
    pub fn local(
        argv: &[String],
        cols: u16,
        rows: u16,
    ) -> Result<(Self, Receiver<TermEvent>), String> {
        let spec = PtySpec {
            argv: argv.to_vec(),
            cwd: None,
            env: Env::Inherit(vec![("TERM".into(), "xterm-256color".into())]),
            cols,
            rows,
        };
        let pty = Pty::spawn(&spec).map_err(|e| format!("{}: {e}", argv.join(" ")))?;
        let reader = pty.reader().map_err(|e| e.to_string())?;
        let pty = Arc::new(Mutex::new(pty));
        let (tx, rx) = mpsc::channel();
        let waiter = Arc::clone(&pty);
        thread::Builder::new()
            .name("local-pty".into())
            .spawn(move || pump_local(reader, &tx, &waiter))
            .map_err(|e| e.to_string())?;
        Ok((Self::Local { pty }, rx))
    }

    /// A source fed by its owner; the receiver never yields.
    #[must_use]
    pub fn fed() -> (Self, Receiver<TermEvent>) {
        let (_tx, rx) = mpsc::channel();
        (Self::Fed { typed: None }, rx)
    }

    /// As [`Self::fed`], keeping the bytes keys send in `typed`.
    #[must_use]
    pub fn fed_recording(typed: Arc<Mutex<Vec<u8>>>) -> (Self, Receiver<TermEvent>) {
        let (_tx, rx) = mpsc::channel();
        (Self::Fed { typed: Some(typed) }, rx)
    }

    /// How to find and attach this run again if the daemon drops it; `None` for other sources.
    #[must_use]
    pub fn plan(&self) -> Option<super::reconnect::Plan> {
        match self {
            Self::Run { id, hold, opts, .. } => Some(super::reconnect::Plan {
                opts: opts.clone(),
                run_id: id.clone(),
                take_over: hold.is_some(),
            }),
            Self::Local { .. } | Self::Fed { .. } => None,
        }
    }

    /// What the pane header shows.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Run { id, .. } => id.clone(),
            Self::Local { pty } => format!(
                "local pid {}",
                pty.lock().unwrap_or_else(PoisonError::into_inner).pid()
            ),
            Self::Fed { .. } => "replay".to_owned(),
        }
    }

    #[must_use]
    pub fn run_id(&self) -> Option<&str> {
        match self {
            Self::Run { id, .. } => Some(id),
            Self::Local { .. } | Self::Fed { .. } => None,
        }
    }

    pub fn input(&self, bytes: &[u8]) {
        match self {
            Self::Run {
                hold: Some(hold), ..
            } => {
                let _ = hold.send(Cmd::Input(bytes.to_vec()));
            }
            Self::Run { conn, .. } => conn.input(bytes),
            Self::Local { pty } => {
                let _ = pty
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .write(bytes);
            }
            Self::Fed { typed } => {
                if let Some(t) = typed {
                    t.lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .extend_from_slice(bytes);
                }
            }
        }
    }

    /// The pane parsed `bytes` of output: the daemon may send that much more.
    pub fn grant(&self, bytes: usize) {
        if let Self::Run { conn, .. } = self {
            conn.grant(bytes);
        }
    }

    /// The person left the pane: hand an agent's run back so Captain's messages reach it again.
    pub fn release(&self) {
        if let Self::Run {
            hold: Some(hold), ..
        } = self
        {
            let _ = hold.send(Cmd::Release);
        }
    }

    pub fn resize(&self, cols: u16, rows: u16) {
        match self {
            Self::Run { conn, .. } => conn.resize(cols, rows),
            Self::Local { pty } => {
                let _ = pty
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .resize(cols, rows);
            }
            Self::Fed { .. } => {}
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // A local program dies with its pane; a daemon run keeps going (the connection detaches).
        if let Self::Local { pty } = self {
            let _ = pty
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .kill(libc_sighup());
        }
    }
}

const fn libc_sighup() -> i32 {
    1
}

fn pump_local(mut reader: Box<dyn Read + Send>, tx: &Sender<TermEvent>, pty: &Mutex<Pty>) {
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                if tx.send(TermEvent::Output(buf[..n].to_vec())).is_err() {
                    return;
                }
            }
        }
    }
    let exit = pty.lock().unwrap_or_else(PoisonError::into_inner).wait();
    let _ = tx.send(TermEvent::Ended {
        state: "exited".into(),
        exit_code: exit.ok().and_then(|e| e.code).map(i64::from),
    });
}
