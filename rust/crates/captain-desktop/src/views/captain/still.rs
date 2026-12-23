//! Which ▶ stand still. The chat moves up when a message comes: a press meant for one command then
//! landed on the ▶ of a newer one, which ran unread (exploratory LD24, 12/23). A ▶ that came to its
//! place by itself takes no press for a moment; one the person scrolled there does.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// A press this soon after a ▶ came to its place was meant for what was there before.
const READS: Duration = Duration::from_secs(1);
/// Movement this soon after the wheel turned is the person's.
const BY_HAND: Duration = Duration::from_millis(200);

/// A block: its message, and where it starts in it.
pub type Key = (u64, usize);

#[derive(Debug, Clone, Copy)]
struct Place {
    y: f32,
    /// When it came here, unless the person brought it.
    came: Option<Instant>,
}

#[derive(Debug, Default)]
struct Seen {
    places: HashMap<Key, Place>,
    news: Option<Instant>,
    /// When the person last turned the wheel; forgotten when a message comes.
    hand: Option<Instant>,
}

/// Where the ▶ of one chat are. Clones share it.
#[derive(Debug, Clone, Default)]
pub struct Still(Arc<Mutex<Seen>>);

fn within(at: Option<Instant>, now: Instant, long: Duration) -> bool {
    at.is_some_and(|at| now.duration_since(at) < long)
}

impl Still {
    fn lock(&self) -> MutexGuard<'_, Seen> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Messages came or went in the chat on the screen; `kept` are those it has now.
    pub fn news(&self, now: Instant, kept: impl Fn(u64) -> bool) {
        let mut s = self.lock();
        s.news = Some(now);
        s.hand = None;
        s.places.retain(|(message, _), _| kept(*message));
    }

    /// The person turned the wheel.
    pub fn wheel(&self, now: Instant) {
        self.lock().hand = Some(now);
    }

    /// The ▶ of `key` is drawn at height `y`.
    pub fn drawn(&self, key: Key, y: f32, now: Instant) {
        let mut s = self.lock();
        let was = s.places.get(&key).copied();
        if was.is_some_and(|p| (p.y - y).abs() < 1.) {
            return;
        }
        let by_itself = if was.is_some() {
            !within(s.hand, now, BY_HAND)
        } else {
            // Not drawn before: it came with a message, or the person opened or scrolled the chat.
            within(s.news, now, READS)
        };
        let came = by_itself.then_some(now);
        s.places.insert(key, Place { y, came });
    }

    /// The ▶ of `key` has been where it is long enough to be the one a press is for.
    #[must_use]
    pub fn takes_press(&self, key: Key, now: Instant) -> bool {
        let came = self.lock().places.get(&key).and_then(|p| p.came);
        !within(came, now, READS)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Key = (1, 0);
    const B: Key = (2, 0);

    #[test]
    fn a_block_that_came_by_itself_takes_no_press_for_a_moment() {
        let (s, t0) = (Still::default(), Instant::now());
        let at = |ms| t0 + Duration::from_millis(ms);
        // Opening the chat is the person's doing.
        s.drawn(A, 500., at(0));
        assert!(s.takes_press(A, at(1)));
        // A message comes: its block is where the old one was, and that one moved up.
        s.news(at(5000), |_| true);
        s.drawn(A, 400., at(5010));
        s.drawn(B, 500., at(5010));
        // Drawn again without moving: the moment is not started over.
        s.drawn(B, 500., at(5900));
        assert!(!s.takes_press(A, at(5700)) && !s.takes_press(B, at(5700)));
        assert!(s.takes_press(A, at(6100)) && s.takes_press(B, at(6100)));
    }

    #[test]
    fn scrolling_by_hand_does_not_hold_a_press_back_unless_a_message_came() {
        let (s, t0) = (Still::default(), Instant::now());
        let at = |ms| t0 + Duration::from_millis(ms);
        s.drawn(A, 500., at(0));
        s.wheel(at(5000));
        s.drawn(A, 450., at(5010));
        s.drawn(B, 700., at(5010));
        assert!(s.takes_press(A, at(5020)) && s.takes_press(B, at(5020)));
        s.wheel(at(6000));
        s.news(at(6050), |_| true);
        s.drawn(A, 300., at(6060));
        assert!(!s.takes_press(A, at(6100)));
        // Moved with neither: the chat got smaller, or a message grew.
        s.drawn(B, 650., at(9000));
        assert!(!s.takes_press(B, at(9100)));
    }
}
