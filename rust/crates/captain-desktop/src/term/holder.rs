//! Who holds an agent's terminal. The daemon passes keys to an agent's pty only while the run is
//! taken over (TECH_DESIGN §6.2), so a pane takes the run over at the person's first key and hands
//! it back when they leave the pane, the same rule as the TUI's follow pane. Without this every key
//! typed into a worker's pane was silently dropped (Mac mini, 12/20).
//!
//! The daemon can also hand a run back by itself (a dialog it was taken over for got answered, or
//! a message was sent): a key after a quiet spell asks again before it is sent.
//!
//! Calls run on a thread of their own, in order with the keys, so the window never waits on them.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;
use std::time::{Duration, Instant};

use captain_client::{CallOptions, ClientOptions, Connection, TerminalConnection};
use serde_json::{Value, json};

/// After this long without a key, the next key checks the run is still ours.
const TRUST_FOR: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub enum Cmd {
    Input(Vec<u8>),
    Release,
}

/// What the holder should do before sending a key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Take,
    Check,
    Send,
}

/// The holder's memory, apart from IO so the rule is testable.
#[derive(Debug, Default)]
pub struct Hold {
    pub taken: bool,
    pub confirmed_at: Option<Instant>,
}

impl Hold {
    #[must_use]
    pub fn before_key(&self, now: Instant) -> Step {
        match (self.taken, self.confirmed_at) {
            (false, _) => Step::Take,
            (true, Some(at)) if now.duration_since(at) < TRUST_FOR => Step::Send,
            (true, _) => Step::Check,
        }
    }

    pub fn confirmed(&mut self, ours: bool, now: Instant) {
        self.taken = ours;
        self.confirmed_at = ours.then_some(now);
    }
}

/// Starts the holder for `run_id`; dropping the sender hands the run back.
#[must_use]
pub fn spawn(opts: ClientOptions, run_id: String, conn: Arc<TerminalConnection>) -> Sender<Cmd> {
    let (tx, rx) = mpsc::channel();
    let _ = thread::Builder::new()
        .name("run-holder".into())
        .spawn(move || run(&opts, &run_id, &conn, &rx));
    tx
}

fn run(opts: &ClientOptions, run_id: &str, conn: &TerminalConnection, rx: &Receiver<Cmd>) {
    let mut control: Option<Connection> = None;
    let mut hold = Hold::default();
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Cmd::Input(bytes) => {
                let now = Instant::now();
                match hold.before_key(now) {
                    Step::Take => {
                        let ok = takeover(opts, &mut control, run_id, true).is_some();
                        hold.confirmed(ok, now);
                    }
                    Step::Check => {
                        let ours = taken_over(opts, &mut control, run_id).unwrap_or(false);
                        let ours = ours || takeover(opts, &mut control, run_id, true).is_some();
                        hold.confirmed(ours, now);
                    }
                    Step::Send => hold.confirmed_at = Some(now),
                }
                conn.input(&bytes);
            }
            Cmd::Release => release(opts, &mut control, run_id, &mut hold),
        }
    }
    release(opts, &mut control, run_id, &mut hold);
}

fn release(opts: &ClientOptions, control: &mut Option<Connection>, run_id: &str, hold: &mut Hold) {
    if hold.taken {
        let _ = takeover(opts, control, run_id, false);
    }
    *hold = Hold::default();
}

fn call(
    opts: &ClientOptions,
    control: &mut Option<Connection>,
    method: &str,
    params: &Value,
) -> Option<Value> {
    if control.is_none() {
        *control = Connection::connect(opts).ok();
    }
    let res = control
        .as_ref()?
        .call(method, params, &CallOptions::default());
    if res.is_err() {
        // A dead connection is replaced on the next call; a refusal costs one reconnect.
        *control = None;
    }
    res.ok()
}

fn takeover(
    opts: &ClientOptions,
    control: &mut Option<Connection>,
    run_id: &str,
    on: bool,
) -> Option<Value> {
    call(
        opts,
        control,
        "run.takeover",
        &json!({"id": run_id, "on": on}),
    )
}

fn taken_over(
    opts: &ClientOptions,
    control: &mut Option<Connection>,
    run_id: &str,
) -> Option<bool> {
    call(opts, control, "run.get", &json!({"id": run_id}))?
        .get("run")?
        .get("takenOver")?
        .as_bool()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn first_key_takes_the_run() {
        assert_eq!(Hold::default().before_key(Instant::now()), Step::Take);
    }

    #[test]
    fn keys_in_a_burst_go_straight_through() {
        let t = Instant::now();
        let mut h = Hold::default();
        h.confirmed(true, t);
        assert_eq!(h.before_key(t + Duration::from_millis(500)), Step::Send);
    }

    #[test]
    fn a_key_after_a_quiet_spell_checks_first() {
        let t = Instant::now();
        let mut h = Hold::default();
        h.confirmed(true, t);
        assert_eq!(h.before_key(t + TRUST_FOR), Step::Check);
    }

    #[test]
    fn a_failed_take_tries_again_next_key() {
        let mut h = Hold::default();
        h.confirmed(false, Instant::now());
        assert_eq!(h.before_key(Instant::now()), Step::Take);
    }
}
