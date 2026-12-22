//! When Captain tries again to start agents that ended before their first turn (`early_exit.rs`).
//! One that fails is tried again after a pause that grows, and holds nobody else up. When agents
//! on two different tasks fail in a row the cause is most likely not a task's: then one start is
//! tried now and then, and nothing else, until an agent works.

use std::collections::HashMap;
use std::time::{Duration, Instant};

const FIRST: Duration = Duration::from_secs(30);
const LONGEST: Duration = Duration::from_secs(15 * 60);

#[derive(Debug, Default)]
pub(super) struct StartAgain {
    /// For tests: the first pause.
    first: Option<Duration>,
    /// By task ("" for Captain itself): how often in a row, and when to try again.
    tasks: HashMap<String, (u32, Instant)>,
    /// Tasks whose agents failed since one last worked.
    in_a_row: Vec<String>,
    /// While everything is held: how often the start tried meanwhile failed, and the next one.
    held: Option<(u32, Instant)>,
}

/// What the person should hear after a failure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Tell {
    /// The first time, and it is tried again.
    Nothing,
    /// It failed again.
    Alone,
    /// Nothing else starts.
    Held,
}

impl StartAgain {
    pub(super) fn new(first: Option<Duration>) -> Self {
        Self {
            first,
            ..Self::default()
        }
    }

    fn pause(&self, times: u32) -> Duration {
        let first = self.first.unwrap_or(FIRST);
        let grown = first.saturating_mul(1_u32 << times.saturating_sub(1).min(10));
        grown.min(LONGEST)
    }

    pub(super) fn failed(&mut self, task: &str, now: Instant) -> Tell {
        let times = self.tasks.get(task).map_or(0, |t| t.0) + 1;
        if !self.in_a_row.iter().any(|t| t == task) {
            self.in_a_row.push(task.to_owned());
        }
        let mut at = now + self.pause(times);
        let tell = if self.in_a_row.len() > 1 {
            // Longer than the hold, so that another task has its turn first.
            let times = self.held.map_or(0, |h| h.0) + 1;
            self.held = Some((times, now + self.pause(times)));
            at = now + 2 * self.pause(times);
            Tell::Held
        } else if times > 1 {
            Tell::Alone
        } else {
            Tell::Nothing
        };
        self.tasks.insert(task.to_owned(), (times, at));
        tell
    }

    /// An agent on the task works. Whatever failed before failed for a reason of its own.
    pub(super) fn works(&mut self, task: &str) {
        self.tasks.remove(task);
        self.in_a_row.clear();
        if self.held.take().is_some() {
            self.tasks.clear();
        }
    }

    /// Forget it all: the person said to go on.
    pub(super) fn reset(&mut self) {
        *self = Self::new(self.first);
    }

    /// An agent is being started: while everything is held, the only one for now.
    pub(super) fn started(&mut self, now: Instant) {
        if let Some((times, _)) = self.held {
            self.held = Some((times, now + self.pause(times)));
        }
    }

    pub(super) const fn is_held(&self) -> bool {
        self.held.is_some()
    }

    /// Whether no agent may start on the task yet; without a task, on none.
    pub(super) fn waits(&self, task: Option<&str>, now: Instant) -> bool {
        if self.held.is_some_and(|(_, at)| at > now) {
            return true;
        }
        task.and_then(|t| self.tasks.get(t))
            .is_some_and(|(_, at)| *at > now)
    }

    /// When the next start that waits may be tried.
    pub(super) fn next(&self, now: Instant) -> Option<Instant> {
        let later = |t: &(u32, Instant)| Some(t.1).filter(|t| *t > now);
        self.held
            .as_ref()
            .and_then(later)
            .or_else(|| self.tasks.values().filter_map(later).min())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const S: Duration = Duration::from_secs(1);

    #[test]
    fn one_task_that_fails_holds_only_itself() {
        let (mut s, t0) = (StartAgain::default(), Instant::now());
        assert_eq!(s.failed("a", t0), Tell::Nothing);
        assert!(s.waits(Some("a"), t0) && !s.waits(Some("b"), t0) && !s.waits(None, t0));
        assert_eq!(s.next(t0), Some(t0 + 30 * S));
        let t1 = t0 + 30 * S;
        assert!(!s.waits(Some("a"), t1));
        assert_eq!(s.failed("a", t1), Tell::Alone);
        assert_eq!(s.next(t1), Some(t1 + 60 * S));
        for _ in 0..40 {
            s.failed("a", t1);
        }
        assert_eq!(s.next(t1), Some(t1 + LONGEST));
        s.works("a");
        assert!(!s.waits(Some("a"), t1));
    }

    #[test]
    fn two_in_a_row_hold_everything_and_one_start_is_tried_at_a_time() {
        let (mut s, t0) = (StartAgain::default(), Instant::now());
        s.failed("a", t0);
        assert_eq!(s.failed("b", t0), Tell::Held);
        assert!(s.waits(Some("c"), t0) && s.waits(None, t0));
        let t1 = t0 + 30 * S;
        assert!(!s.waits(Some("c"), t1));
        assert!(s.waits(Some("b"), t1), "it had its turn");
        s.started(t1);
        assert!(s.waits(Some("d"), t1), "one at a time");
        assert_eq!(s.failed("c", t1), Tell::Held);
        assert_eq!(s.next(t1), Some(t1 + 60 * S));
        s.works("c");
        assert!(!s.is_held() && !s.waits(Some("a"), t1));
    }

    #[test]
    fn a_success_between_two_failures_holds_nothing() {
        let (mut s, t0) = (StartAgain::default(), Instant::now());
        s.failed("a", t0);
        s.works("b");
        assert_eq!(s.failed("c", t0), Tell::Nothing);
        assert!(s.waits(Some("a"), t0), "its own pause goes on");
    }
}
