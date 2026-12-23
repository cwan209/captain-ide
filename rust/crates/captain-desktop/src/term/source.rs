//! Where a pane's bytes come from: a daemon run (attach, the product path), or a local program on
//! our own pty (`--local`, for render and flood tests without a daemon). Both deliver
//! `captain_client::TermEvent`s on a channel, so the pane does not care which.

use std::io::Read;
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex, PoisonError};

use super::holder::{self, Cmd};
use super::reconnect::{LOST, Plan};
use std::thread;
use std::time::Duration;

use captain_client::{ClientOptions, TermEvent, TerminalConnection};
use captain_mux::pty::{Env, ExitWatch, Pty, PtySpec};
use captain_protocol::{CaptainError, ErrorCode};

/// How far the daemon may run ahead of what the pane has parsed (protocol 1.26.0 credit). A
/// flooding pane parses ~10 MB/s, so this is ~25 ms of work; past it the daemon drops output and
/// sends the latest screen once the pane catches up.
pub const CREDIT_WINDOW: u32 = 256 * 1024;

/// The same limit for a program on our own pty: past it nothing is read, the pty fills up and the
/// program waits. Without it Ctrl-C on `yes` showed 39 s later and the app grew to 1.7 GB (Mac
/// mini, 12/23, debug build).
#[derive(Debug, Default)]
pub struct Credit {
    ahead: Mutex<Ahead>,
    changed: Condvar,
}

#[derive(Debug, Default)]
struct Ahead {
    /// Read and not parsed yet.
    bytes: usize,
    /// The pane is gone.
    over: bool,
}

impl Credit {
    fn change(&self, f: impl FnOnce(&mut Ahead)) {
        f(&mut self.ahead.lock().unwrap_or_else(PoisonError::into_inner));
        self.changed.notify_all();
    }

    /// Waits until the pane has caught up; false when it is gone.
    fn wait(&self) -> bool {
        let ahead = self.ahead.lock().unwrap_or_else(PoisonError::into_inner);
        let ahead = self
            .changed
            .wait_while(ahead, |a| !a.over && a.bytes >= CREDIT_WINDOW as usize)
            .unwrap_or_else(PoisonError::into_inner);
        !ahead.over
    }
}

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
    /// A run the daemon did not answer for yet: `reconnect.rs` puts the attached one in its place.
    Waiting(Plan),
    Local {
        pty: Arc<Mutex<Pty>>,
        credit: Arc<Credit>,
    },
    /// No program: the owner feeds output with `TermPane::feed` (a recorded run's replay, tests).
    /// Keys go to `typed` when there is one (tests of what a key sends); resizes go nowhere.
    Fed { typed: Option<Arc<Mutex<Vec<u8>>>> },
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
        Self::attach_or_wait(opts, run_id, (cols, rows), true)
    }

    /// Attaches Captain's own terminal, whose keys the daemon takes without a take-over (a
    /// take-over would hold every agent message while the cursor sits in the pane).
    pub fn attach_direct(
        opts: &ClientOptions,
        run_id: &str,
        cols: u16,
        rows: u16,
    ) -> Result<(Self, Receiver<TermEvent>), String> {
        Self::attach_or_wait(opts, run_id, (cols, rows), false)
    }

    /// A page opened while the daemon was busy or restarting kept a dead terminal until the app was
    /// restarted (exploratory test 12/23): it starts as one that lost the daemon instead.
    fn attach_or_wait(
        opts: &ClientOptions,
        run_id: &str,
        (cols, rows): (u16, u16),
        take_over: bool,
    ) -> Result<(Self, Receiver<TermEvent>), String> {
        match Self::attach_run(opts, run_id, cols, rows, take_over) {
            Err(e) if e.code() == ErrorCode::DaemonUnavailable => {
                let (tx, rx) = mpsc::channel();
                let _ = tx.send(TermEvent::Error(LOST.into()));
                let plan = Plan {
                    opts: opts.clone(),
                    run_id: run_id.to_owned(),
                    take_over,
                };
                Ok((Self::Waiting(plan), rx))
            }
            done => done.map_err(|e| format!("{run_id}: {}", e.body.message)),
        }
    }

    pub(super) fn attach_run(
        opts: &ClientOptions,
        run_id: &str,
        cols: u16,
        rows: u16,
        take_over: bool,
    ) -> Result<(Self, Receiver<TermEvent>), CaptainError> {
        let (conn, rx) =
            TerminalConnection::attach_metered(opts, run_id, cols, rows, Some(CREDIT_WINDOW))?;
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
        Self::local_in(argv, None, Vec::new(), false, (cols, rows))
    }

    /// The person's own shell (`argv`) in `dir`, on a pty nothing but this app holds.
    pub fn shell(
        argv: &[String],
        dir: Option<PathBuf>,
        cols: u16,
        rows: u16,
    ) -> Result<(Self, Receiver<TermEvent>), String> {
        let set = |k: &str| std::env::var_os(k).is_some_and(|v| !v.is_empty());
        let mut env = vec![("COLORTERM".into(), "truecolor".into())];
        // An app started from the Dock has no locale, and zsh then shows Chinese as `<e4><b8>`.
        if !["LC_ALL", "LC_CTYPE", "LANG"].into_iter().any(set) {
            env.push(("LANG".into(), "en_US.UTF-8".into()));
        }
        // A folder that is gone must not cost the person their terminal.
        let dir = dir.filter(|d| d.is_dir());
        Self::local_in(argv, dir, env, true, (cols, rows))
    }

    /// `ends_with_program`: over when `argv` exits, though a job it left behind still holds the
    /// pty. Otherwise it is over when the last of them is gone.
    fn local_in(
        argv: &[String],
        cwd: Option<PathBuf>,
        mut env: Vec<(String, String)>,
        ends_with_program: bool,
        (cols, rows): (u16, u16),
    ) -> Result<(Self, Receiver<TermEvent>), String> {
        env.push(("TERM".into(), "xterm-256color".into()));
        let spec = PtySpec {
            argv: argv.to_vec(),
            cwd,
            env: Env::Inherit(env),
            cols,
            rows,
        };
        let pty = Pty::spawn(&spec).map_err(|e| format!("{}: {e}", argv.join(" ")))?;
        let reader = pty.reader().map_err(|e| e.to_string())?;
        let pty = Arc::new(Mutex::new(pty));
        let (tx, rx) = mpsc::channel();
        let waiter = Arc::clone(&pty);
        let credit = Arc::new(Credit::default());
        let metered = Arc::clone(&credit);
        let watch = ends_with_program.then(|| {
            pty.lock()
                .unwrap_or_else(PoisonError::into_inner)
                .exit_watch()
        });
        thread::Builder::new()
            .name("local-pty".into())
            .spawn(move || pump_local(reader, &tx, &metered, &waiter, watch))
            .map_err(|e| e.to_string())?;
        Ok((Self::Local { pty, credit }, rx))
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
    pub fn plan(&self) -> Option<Plan> {
        match self {
            Self::Run { id, hold, opts, .. } => Some(Plan {
                opts: opts.clone(),
                run_id: id.clone(),
                take_over: hold.is_some(),
            }),
            Self::Waiting(plan) => Some(plan.clone()),
            Self::Local { .. } | Self::Fed { .. } => None,
        }
    }

    /// What the pane header shows.
    #[must_use]
    pub fn label(&self) -> String {
        match self {
            Self::Run { id, .. } => id.clone(),
            Self::Waiting(plan) => plan.run_id.clone(),
            Self::Local { pty, .. } => format!(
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
            Self::Waiting(plan) => Some(&plan.run_id),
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
            Self::Waiting(_) => {}
            Self::Local { pty, .. } => {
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

    /// The pane parsed `bytes` of output: that much more may come.
    pub fn grant(&self, bytes: usize) {
        match self {
            Self::Run { conn, .. } => conn.grant(bytes),
            Self::Local { credit, .. } => {
                credit.change(|a| a.bytes = a.bytes.saturating_sub(bytes));
            }
            Self::Waiting(_) | Self::Fed { .. } => {}
        }
    }

    /// Whether the shell on our own pty is running something that ends with the app.
    #[must_use]
    pub fn runs_something(&self) -> bool {
        match self {
            Self::Local { pty, .. } => pty
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .runs_something(),
            // A daemon run goes on without the app.
            Self::Run { .. } | Self::Waiting(_) | Self::Fed { .. } => false,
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
            Self::Local { pty, .. } => {
                let _ = pty
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .resize(cols, rows);
            }
            Self::Waiting(_) | Self::Fed { .. } => {}
        }
    }
}

impl Drop for Source {
    fn drop(&mut self) {
        // A local program dies with its pane; a daemon run keeps going (the connection detaches).
        if let Self::Local { pty, credit } = self {
            credit.change(|a| a.over = true);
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

/// How long the program's last words may take to arrive after it exited.
const LAST_WORDS: Duration = Duration::from_millis(300);

fn pump_local(
    reader: Box<dyn Read + Send>,
    tx: &Sender<TermEvent>,
    credit: &Arc<Credit>,
    pty: &Mutex<Pty>,
    watch: Option<ExitWatch>,
) {
    if let Some(watch) = watch {
        let (done, read_all) = mpsc::channel::<()>();
        let out = tx.clone();
        let metered = Arc::clone(credit);
        let reading = thread::Builder::new()
            .name("local-pty-read".into())
            .spawn(move || {
                forward_output(reader, &out, &metered);
                drop(done);
            });
        if reading.is_ok() {
            let _ = watch.wait();
            // Nothing is ever sent: this ends when the reader does, or in time.
            let _ = read_all.recv_timeout(LAST_WORDS);
        }
    } else {
        forward_output(reader, tx, credit);
    }
    let exit = pty.lock().unwrap_or_else(PoisonError::into_inner).wait();
    let _ = tx.send(TermEvent::Ended {
        state: "exited".into(),
        exit_code: exit.ok().and_then(|e| e.code).map(i64::from),
    });
}

/// Until nothing holds the pty any more, or nobody listens.
fn forward_output(mut reader: Box<dyn Read + Send>, tx: &Sender<TermEvent>, credit: &Credit) {
    let mut buf = vec![0u8; 64 * 1024];
    while credit.wait() {
        match reader.read(&mut buf) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                credit.change(|a| a.bytes += n);
                if tx.send(TermEvent::Output(buf[..n].to_vec())).is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(script: &str, dir: Option<PathBuf>) -> String {
        let argv = ["/bin/sh", "-c", script].map(str::to_owned);
        let (_source, rx) = Source::shell(&argv, dir, 200, 24).unwrap();
        let mut out = Vec::new();
        while let Ok(ev) = rx.recv_timeout(Duration::from_secs(20)) {
            match ev {
                TermEvent::Output(b) => out.extend(b),
                TermEvent::Ended { exit_code, .. } => {
                    assert_eq!(exit_code, Some(0));
                    return String::from_utf8_lossy(&out).into_owned();
                }
                _ => {}
            }
        }
        panic!("the shell did not end");
    }

    #[test]
    fn a_shell_starts_in_its_folder_with_a_locale_and_colours() {
        let dir = tempfile::tempdir().unwrap();
        let at = dir.path().canonicalize().unwrap();
        let script =
            r#"pwd -P; echo "$TERM $COLORTERM"; [ -n "$LC_ALL$LC_CTYPE$LANG" ] && echo has-locale"#;
        let out = run(script, Some(at.clone()));
        assert!(out.contains(&*at.to_string_lossy()), "{out}");
        assert!(out.contains("xterm-256color truecolor"), "{out}");
        assert!(out.contains("has-locale"), "{out}");
    }

    /// `exit` with a server still running in the background left the pane open (Linux, 12/23).
    #[test]
    fn it_ends_with_the_shell_not_with_a_job_left_behind() {
        let started = std::time::Instant::now();
        assert!(run("sleep 12 & echo bye; exit 0", None).contains("bye"));
        assert!(started.elapsed() < Duration::from_secs(8));
    }

    /// `yes` ran far ahead of the pane, which then took 39 s to show the Ctrl-C.
    #[test]
    fn a_flood_waits_for_the_pane() {
        let argv = ["/bin/sh", "-c", "yes"].map(str::to_owned);
        let (source, rx) = Source::shell(&argv, None, 80, 24).unwrap();
        // All there is when nothing is parsed: silence for half a second.
        let unread = || -> usize {
            let next = || rx.recv_timeout(Duration::from_millis(500)).ok();
            let size = |ev| match ev {
                TermEvent::Output(b) => b.len(),
                _ => 0,
            };
            std::iter::from_fn(next).map(size).sum()
        };
        let window = CREDIT_WINDOW as usize;
        let first = unread();
        assert!((window..window + 64 * 1024).contains(&first), "{first}");
        source.grant(first);
        assert!(unread() >= window, "it goes on once the pane caught up");
    }

    #[test]
    fn a_folder_that_is_gone_does_not_stop_the_shell() {
        assert!(run("echo up", Some("/no/such/folder".into())).contains("up"));
    }
}
