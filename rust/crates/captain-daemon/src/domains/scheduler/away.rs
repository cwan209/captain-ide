//! Making a worktree downloads what the repository does not hold (Git LFS, a partial clone). With
//! the network away for a moment that failed, and the task and all behind it stood still until
//! somebody touched it (round 151, 12/26). Such a start is tried again by itself, as a push is.

use std::collections::HashMap;
use std::time::Instant;

use captain_protocol::CaptainError;

use crate::domains::git::ship::{PAUSES, is_offline};

/// Starts that wait for the network, by task: how often tried again, and when next.
#[derive(Debug, Default)]
pub(super) struct Away(HashMap<String, (usize, Instant)>);

impl Away {
    /// Whether the start that ended with `err` is tried again by itself. Not for good: after the
    /// last pause it is a failure like any other, and the person hears of it.
    pub(super) fn again(&mut self, task: &str, err: &CaptainError, now: Instant) -> bool {
        let tried = self.0.remove(task).map_or(0, |(n, _)| n);
        let pause = PAUSES.get(tried).filter(|_| is_offline(&err.body.message));
        if let Some(pause) = pause {
            self.0.insert(task.to_owned(), (tried + 1, now + *pause));
        }
        pause.is_some()
    }

    pub(super) fn waits(&self, task: &str, now: Instant) -> bool {
        self.0.get(task).is_some_and(|(_, at)| *at > now)
    }

    pub(super) fn over(&mut self, task: &str) {
        self.0.remove(task);
    }

    /// When the next one is tried.
    pub(super) fn next(&self, now: Instant) -> Option<Instant> {
        self.0
            .values()
            .map(|(_, at)| *at)
            .filter(|t| *t > now)
            .min()
    }
}

#[cfg(test)]
mod tests {
    use captain_protocol::ErrorCode;

    use super::*;

    #[test]
    fn only_the_network_is_waited_for_and_not_for_good() {
        let err = |m: &str| CaptainError::new(ErrorCode::Internal, m);
        let gone = err("git worktree add failed (128): dial tcp: lookup lfs.test: no such host");
        let mut a = Away::default();
        let mut now = Instant::now();
        assert!(!a.again(
            "t",
            &err("git worktree add failed (128): No space left"),
            now
        ));
        assert_eq!(a.next(now), None);
        for p in PAUSES {
            assert!(a.again("t", &gone, now));
            assert!(a.waits("t", now) && !a.waits("other", now));
            assert_eq!(a.next(now), Some(now + p));
            now += p;
            assert!(!a.waits("t", now));
        }
        assert!(!a.again("t", &gone, now));
        // Changed by the person after the card: it begins anew.
        assert!(a.again("t", &gone, now));
        a.over("t");
        assert_eq!(a.next(now), None);
    }
}
