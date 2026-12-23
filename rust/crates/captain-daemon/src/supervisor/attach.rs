//! A terminal on a run: its keys go in, the screen and what follows come out.

use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::Duration;

use super::{Io, Managed, SupervisorHooks, apply_size, lock};
use crate::terminal::{TerminalClient, TerminalSink};

pub(super) struct Client {
    pub(super) m: Arc<Managed>,
    pub(super) id: u64,
    pub(super) hooks: Arc<dyn SupervisorHooks>,
}

/// A message for a terminal the person types into waits while they have a line half typed, so
/// it lands after their Enter rather than inside their words. Keys idle this long count as
/// abandoned; and it never waits longer than `HALF_LINE_MAX` in all.
pub(super) const HALF_LINE_IDLE: Duration = Duration::from_secs(5);

pub(super) const HALF_LINE_MAX: Duration = Duration::from_secs(120);

pub(super) async fn wait_for_line(m: &Managed) {
    if !m.direct.load(Ordering::SeqCst) {
        return;
    }
    let start = std::time::Instant::now();
    while start.elapsed() < HALF_LINE_MAX {
        let busy = lock(&m.half_line).is_some_and(|t| t.elapsed() < HALF_LINE_IDLE);
        if !busy {
            return;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Whether, after `bytes`, the person has words on the line not yet sent: text after the last
/// Enter. Escape sequences alone (focus reports, arrows) leave it as it was.
pub(super) fn half_line_after(bytes: &[u8], before: bool) -> bool {
    if bytes.first() == Some(&0x1b) {
        return before;
    }
    match bytes.iter().rposition(|b| *b == b'\r' || *b == b'\n') {
        Some(at) => at + 1 < bytes.len(),
        None => before || !bytes.is_empty(),
    }
}

impl TerminalClient for Client {
    fn input(&self, bytes: &[u8]) {
        let direct = self.m.direct.load(Ordering::SeqCst);
        if (direct || self.m.taken_over.load(Ordering::SeqCst))
            && let Io::Pty(p) = &self.m.io
        {
            if direct {
                let mut h = lock(&self.m.half_line);
                *h = half_line_after(bytes, h.is_some()).then(std::time::Instant::now);
            } else {
                // Captain's own terminal is its chat; only a take-over's lines go on a task.
                let lines = lock(&self.m.typed).feed(bytes);
                for line in lines {
                    self.hooks.typed(&self.m.run_id, line);
                }
            }
            let _ = p.write(bytes);
        }
    }

    fn resize(&self, cols: u16, rows: u16) {
        if let Some(entry) = lock(&self.m.view).sinks.get_mut(&self.id) {
            entry.1 = Some((cols, rows));
        }
        apply_size(&self.m, None);
    }

    fn resync(&self, emit: &mut dyn FnMut(&str, u16, u16)) {
        let v = lock(&self.m.view);
        let (cols, rows) = v.screen.size();
        emit(&v.screen.snapshot_ansi(true), cols, rows);
    }
}

impl Drop for Client {
    fn drop(&mut self) {
        // The smallest client left: the others get their room back.
        let had_size = lock(&self.m.view)
            .sinks
            .remove(&self.id)
            .is_some_and(|(_, s)| s.is_some());
        if had_size {
            apply_size(&self.m, None);
        }
    }
}

pub(super) struct SinkArc(pub(super) Box<dyn TerminalSink>);

impl TerminalSink for SinkArc {
    fn output(&self, bytes: &[u8]) {
        self.0.output(bytes);
    }
    fn ended(&self, exit_code: Option<i32>, stopped_by_us: bool) {
        self.0.ended(exit_code, stopped_by_us);
    }
}

#[cfg(test)]
mod line_tests {
    use super::half_line_after;

    #[test]
    fn a_half_typed_line_is_words_after_the_last_enter() {
        assert!(half_line_after(b"hel", false));
        assert!(!half_line_after(b"lo\r", true));
        assert!(half_line_after(b"\rnext", false));
        assert!(
            half_line_after(b"\x1b[O", true),
            "a focus report changes nothing"
        );
        assert!(!half_line_after(b"\x1b[I", false));
    }
}
