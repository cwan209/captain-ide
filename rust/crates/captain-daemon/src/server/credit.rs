//! Credit flow control for a terminal connection (protocol 1.26.0, attach `credit`).
//!
//! A client that parses slower than a run prints (the desktop app with six flooding panes) used to
//! read the socket as fast as it could and queue the bytes on its side, so its screen fell further
//! and further behind. With credit the client says how many bytes it has finished with; when it
//! runs out the daemon drops output instead of queueing it, and when credit comes back it sends one
//! fresh snapshot: a slow client sees the latest screen, never a backlog (after herdr's viewers).
//!
//! `take` runs under the run's view lock (the supervisor fans output out there), and so does the
//! snapshot a grant triggers, so no output falls between "starved" and the snapshot. `take` and
//! `grant` share one lock of their own: with separate atomics a grant could read "not starved"
//! just before a concurrent `take` set it, ask for no snapshot, and leave the client starved with
//! credit in hand and nothing more to grant (a pane re-attached to a resumed Claude run went
//! silent this way, Mac mini 12/20).

use std::sync::{Mutex, PoisonError};

/// A client may not bank more than this, whatever it grants.
const MAX_CREDIT: i64 = 1 << 32;

#[derive(Debug)]
struct Inner {
    credit: i64,
    /// Output was dropped since the last snapshot: the client's screen is stale.
    starved: bool,
}

#[derive(Debug)]
pub struct Flow(Mutex<Inner>);

impl Flow {
    #[must_use]
    pub fn new(window: u32) -> Self {
        Self(Mutex::new(Inner {
            credit: i64::from(window),
            starved: false,
        }))
    }

    fn inner(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Whether `len` bytes of output go to the client. A chunk may overdraw: holding it back would
    /// only delay the bytes the client is about to ask for.
    pub fn take(&self, len: usize) -> bool {
        let mut f = self.inner();
        if f.starved {
            return false;
        }
        if f.credit <= 0 {
            f.starved = true;
            tracing::debug!(
                credit = f.credit,
                "terminal client starved: dropping output"
            );
            return false;
        }
        f.credit = f.credit.saturating_sub(as_credit(len));
        true
    }

    /// Counts bytes sent outside `take` (the attach snapshot).
    pub fn charge(&self, len: usize) {
        let mut f = self.inner();
        f.credit = f.credit.saturating_sub(as_credit(len));
    }

    /// Adds the client's grant. True when the client went without output and can now take a
    /// snapshot.
    pub fn grant(&self, bytes: u32) -> bool {
        let mut f = self.inner();
        f.credit = f.credit.saturating_add(i64::from(bytes)).min(MAX_CREDIT);
        let resync = f.starved && f.credit > 0;
        if f.starved {
            tracing::debug!(
                credit = f.credit,
                bytes,
                resync,
                "credit granted while starved"
            );
        }
        resync
    }

    #[must_use]
    pub fn starved(&self) -> bool {
        self.inner().starved
    }

    /// A snapshot of `len` screen bytes replaced everything dropped.
    pub fn resynced(&self, len: usize) {
        let mut f = self.inner();
        f.starved = false;
        f.credit = f.credit.saturating_sub(as_credit(len));
        tracing::debug!(credit = f.credit, len, "terminal client resynced");
    }
}

fn as_credit(len: usize) -> i64 {
    i64::try_from(len).unwrap_or(MAX_CREDIT)
}

/// The screen bytes in a `snapshot` payload (`[u32 BE header len][header][screen]`): what the
/// client grants back for it.
#[must_use]
pub fn snapshot_screen_len(payload: &[u8]) -> usize {
    let header = payload
        .get(..4)
        .map_or(0, |b| u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as usize);
    payload.len().saturating_sub(4 + header)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_flows_until_credit_runs_out_then_drops() {
        let f = Flow::new(100);
        assert!(f.take(60));
        assert!(f.take(60), "a chunk may overdraw");
        assert!(!f.take(1));
        assert!(f.starved());
        assert!(!f.grant(10), "still in debt: no snapshot yet");
        assert!(
            !f.take(1),
            "a starved client gets nothing until its snapshot"
        );
        assert!(f.grant(100));
        f.resynced(30);
        assert!(!f.starved());
        assert!(f.take(1));
    }

    #[test]
    fn a_grant_while_flowing_asks_for_no_snapshot() {
        let f = Flow::new(10);
        assert!(f.take(5));
        assert!(!f.grant(5));
    }

    #[test]
    fn credit_is_capped() {
        let f = Flow::new(u32::MAX);
        for _ in 0..4 {
            f.grant(u32::MAX);
        }
        f.charge(usize::try_from(MAX_CREDIT).unwrap_or(usize::MAX));
        assert!(!f.take(1), "the cap held: nothing left after spending it");
    }

    #[test]
    fn snapshot_len_skips_the_header() {
        let mut p = 3u32.to_be_bytes().to_vec();
        p.extend_from_slice(b"{}x");
        p.extend_from_slice("中".as_bytes());
        assert_eq!(snapshot_screen_len(&p), 3);
        assert_eq!(snapshot_screen_len(&[1]), 0);
    }

    #[test]
    fn a_grant_racing_the_take_that_starves_still_asks_for_the_snapshot() {
        use std::sync::Arc;
        for _ in 0..2000 {
            let f = Arc::new(Flow::new(1));
            assert!(f.take(1), "spends the window");
            let taker = Arc::clone(&f);
            let t = std::thread::spawn(move || taker.take(1));
            let asked = f.grant(1);
            let took = t.join().unwrap_or(true);
            // Starved with credit and no snapshot asked for: the client would wait forever.
            let stuck = f.starved() && !asked;
            assert!(!stuck, "took={took} asked={asked}");
        }
    }
}
