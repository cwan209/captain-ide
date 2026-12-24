//! The conversation as it stays once a run has ended. Claude draws on the alternate screen, which
//! has no scrollback, and only as much as fits: a task accepted from a card that left its terminal
//! 22 rows kept 22 rows of its last answer (Mac mini 12/23, 5 of 5). So before it is asked to go,
//! its terminal is made very tall. It draws all of it again, in some 15 ms, and that is what the
//! keyframe at the stop holds, as text that scrolls.

use std::sync::atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering};
use std::time::Duration;

use tokio::time::Instant;

use super::{Io, MAX_TERMINAL_SIZE, Managed, lock};

/// No answer to the new size by then: it does not draw again. On a busy machine 400 ms were too
/// short, and the run kept its last screen only (Mac mini, three times on 12/24).
const FIRST: Duration = Duration::from_millis(2000);
/// Quiet for so long, it is done.
const QUIET: Duration = Duration::from_millis(100);
/// So long after it began it is still writing an answer: the stop does not wait for that.
const AT_MOST: Duration = Duration::from_millis(1000);

#[derive(Default)]
pub(super) struct LastLook {
    /// How many rows the terminal had before; 0 when it was not made tall.
    rows: AtomicU16,
    written: AtomicU64,
    /// From here on the program is leaving.
    over: AtomicBool,
}

impl LastLook {
    pub(super) fn rows(&self) -> Option<u16> {
        Some(self.rows.load(Ordering::SeqCst)).filter(|r| *r > 0)
    }

    pub(super) fn wrote(&self, bytes: usize) {
        self.written.fetch_add(bytes as u64, Ordering::SeqCst);
    }

    pub(super) fn end(&self) {
        self.over.store(true, Ordering::SeqCst);
    }

    pub(super) fn over(&self) -> bool {
        self.over.load(Ordering::SeqCst)
    }
}

/// Has a full-screen program draw everything it has, and waits until it did. Call it once the run
/// is marked as stopping: clients then no longer get its output.
pub(super) async fn draw_all(m: &Managed) {
    let look = &m.last_look;
    let Io::Pty(pty) = &m.io else { return };
    let before = {
        let mut v = lock(&m.view);
        if look.rows().is_some() || v.screen.conversation_ansi().is_none() {
            return;
        }
        let (cols, rows) = v.screen.size();
        look.rows.store(rows, Ordering::SeqCst);
        let before = look.written.load(Ordering::SeqCst);
        v.screen.resize(cols, MAX_TERMINAL_SIZE);
        pty.resize(cols, MAX_TERMINAL_SIZE);
        before
    };
    let start = Instant::now();
    let mut began = None;
    let (mut seen, mut at) = (before, start);
    loop {
        tokio::time::sleep(Duration::from_millis(20)).await;
        let now = look.written.load(Ordering::SeqCst);
        if now != seen {
            (seen, at) = (now, Instant::now());
            began.get_or_insert(at);
        }
        let done = match began {
            None => start.elapsed() >= FIRST,
            Some(began) => at.elapsed() >= QUIET || began.elapsed() >= AT_MOST,
        };
        if done {
            break;
        }
    }
}
