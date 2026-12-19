//! Per-target message buffer (§14.5): lines for one run wait `window` and go out as one message,
//! and a target is woken at most once per `min_interval`; lines arriving meanwhile keep merging.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, Weak};
use std::time::Duration;

use tokio::time::Instant;

/// Receives a target and its merged lines.
pub type Send = Arc<dyn Fn(&str, Vec<String>) + std::marker::Send + Sync>;

struct Pending {
    lines: Vec<String>,
    /// Bumped when the timer is replaced, so an older timer finds nothing to flush.
    generation: u64,
}

#[derive(Default)]
struct State {
    pending: HashMap<String, Pending>,
    last_sent: HashMap<String, Instant>,
    next_generation: u64,
}

pub struct Coalescer {
    window: Duration,
    min_interval: Duration,
    send: Send,
    state: Mutex<State>,
}

impl std::fmt::Debug for Coalescer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Coalescer")
            .field("window", &self.window)
            .field("min_interval", &self.min_interval)
            .finish_non_exhaustive()
    }
}

impl Coalescer {
    #[must_use]
    pub fn new(window: Duration, min_interval: Duration, send: Send) -> Arc<Self> {
        Arc::new(Self {
            window,
            min_interval,
            send,
            state: Mutex::default(),
        })
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// `urgent` skips the once-per-interval limit (still merged over `window`): a handover to a
    /// leader waited 4 more minutes behind an FYI it had just been sent (Mac mini 12/17).
    /// Must be called inside a tokio runtime.
    pub fn add(self: &Arc<Self>, target: &str, line: &str, urgent: bool) {
        let mut st = self.state();
        st.next_generation += 1;
        let generation = st.next_generation;
        if let Some(p) = st.pending.get_mut(target) {
            if !p.lines.iter().any(|l| l == line) {
                p.lines.push(line.to_owned());
            }
            if urgent {
                p.generation = generation;
                drop(st);
                self.schedule(target, generation, self.window);
            }
            return;
        }
        let wait = match st.last_sent.get(target) {
            Some(last) if !urgent => (*last + self.min_interval)
                .saturating_duration_since(Instant::now())
                .max(self.window),
            _ => self.window,
        };
        st.pending.insert(
            target.to_owned(),
            Pending {
                lines: vec![line.to_owned()],
                generation,
            },
        );
        drop(st);
        self.schedule(target, generation, wait);
    }

    fn schedule(self: &Arc<Self>, target: &str, generation: u64, wait: Duration) {
        let me: Weak<Self> = Arc::downgrade(self);
        let target = target.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(wait).await;
            if let Some(me) = me.upgrade() {
                me.flush(&target, generation);
            }
        });
    }

    fn flush(&self, target: &str, generation: u64) {
        let lines = {
            let mut st = self.state();
            if st
                .pending
                .get(target)
                .is_none_or(|p| p.generation != generation)
            {
                return;
            }
            let Some(p) = st.pending.remove(target) else {
                return;
            };
            st.last_sent.insert(target.to_owned(), Instant::now());
            p.lines
        };
        (self.send)(target, lines);
    }

    /// Drops what is waiting (shutdown).
    pub fn stop(&self) {
        self.state().pending.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Sent = Arc<Mutex<Vec<(String, Vec<String>)>>>;

    fn coalescer(window_ms: u64, min_ms: u64) -> (Arc<Coalescer>, Sent) {
        let sent: Sent = Arc::default();
        let s2 = Arc::clone(&sent);
        let c = Coalescer::new(
            Duration::from_millis(window_ms),
            Duration::from_millis(min_ms),
            Arc::new(move |t, l| s2.lock().unwrap().push((t.to_owned(), l))),
        );
        (c, sent)
    }

    #[tokio::test(start_paused = true)]
    async fn merges_within_the_window_and_dedupes() {
        let (c, sent) = coalescer(100, 1000);
        c.add("r1", "a", false);
        c.add("r1", "b", false);
        c.add("r1", "a", false);
        c.add("r2", "x", false);
        tokio::time::sleep(Duration::from_millis(150)).await;
        let mut s = sent.lock().unwrap().clone();
        s.sort();
        assert_eq!(
            s,
            vec![
                ("r1".into(), vec!["a".into(), "b".into()]),
                ("r2".into(), vec!["x".into()])
            ]
        );
    }

    #[tokio::test(start_paused = true)]
    async fn one_wake_per_interval_unless_urgent() {
        let (c, sent) = coalescer(100, 1000);
        c.add("r1", "a", false);
        tokio::time::sleep(Duration::from_millis(150)).await;
        c.add("r1", "fyi", false);
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert_eq!(sent.lock().unwrap().len(), 1, "held back by the interval");
        // An urgent line rides along and cuts the wait down to the window.
        c.add("r1", "handover", true);
        tokio::time::sleep(Duration::from_millis(150)).await;
        let s = sent.lock().unwrap().clone();
        assert_eq!(s.len(), 2);
        assert_eq!(s[1].1, vec!["fyi".to_owned(), "handover".to_owned()]);
    }

    #[tokio::test(start_paused = true)]
    async fn stop_drops_what_waits() {
        let (c, sent) = coalescer(100, 0);
        c.add("r1", "a", false);
        c.stop();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert!(sent.lock().unwrap().is_empty());
    }
}
