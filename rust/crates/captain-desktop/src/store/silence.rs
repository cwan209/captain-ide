//! A daemon that is there but answers nothing: the connection stays, so nothing said so, and what
//! the person did seemed to be ignored (exploration, 12/23: it stood still for 20 s).
//!
//! Some calls take minutes (landing a tree), so a slow answer alone means nothing. Only then is the
//! daemon asked something it answers at once.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError};
use std::time::Duration;

/// How long a call may take before the daemon is asked whether it is there.
const SLOW: Duration = Duration::from_secs(5);
/// How long it may take to say so.
const PATIENCE: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub struct Silence {
    slow: Duration,
    patience: Duration,
    /// One check at a time, however many calls wait.
    checking: AtomicBool,
    tell: async_channel::Sender<bool>,
}

impl Silence {
    /// Whether the daemon is silent arrives on the receiver, each time it changes.
    #[must_use]
    pub fn new() -> (Self, async_channel::Receiver<bool>) {
        Self::with(SLOW, PATIENCE)
    }

    fn with(slow: Duration, patience: Duration) -> (Self, async_channel::Receiver<bool>) {
        let (tell, told) = async_channel::unbounded();
        let checking = AtomicBool::new(false);
        (
            Self {
                slow,
                patience,
                checking,
                tell,
            },
            told,
        )
    }

    /// Waits for `answer`; `None` once the connection is gone. `ask` sends a question that the
    /// daemon answers at once.
    pub fn wait<T, P>(
        &self,
        answer: &Receiver<T>,
        ask: impl Fn() -> Option<Receiver<P>>,
    ) -> Option<T> {
        loop {
            match answer.recv_timeout(self.slow) {
                Ok(a) => return Some(a),
                Err(RecvTimeoutError::Disconnected) => return None,
                Err(RecvTimeoutError::Timeout) => {}
            }
            if !self.checking.swap(true, Ordering::Relaxed) {
                if let Some(pong) = ask() {
                    self.check(&pong);
                }
                self.checking.store(false, Ordering::Relaxed);
            }
        }
    }

    fn check<P>(&self, pong: &Receiver<P>) {
        if matches!(
            pong.recv_timeout(self.patience),
            Err(RecvTimeoutError::Timeout)
        ) {
            let _ = self.tell.send_blocking(true);
            // An answer or a closed connection: either way it is not silent any more.
            let _ = pong.recv();
            let _ = self.tell.send_blocking(false);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::channel;
    use std::thread;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_slow_call_to_a_daemon_that_is_there_says_nothing() {
        let (s, told) = Silence::with(10 * MS, 2000 * MS);
        let (tx, rx) = channel();
        thread::spawn(move || {
            thread::sleep(80 * MS);
            let _ = tx.send(7);
        });
        let ask = || {
            let (tx, rx) = channel();
            let _ = tx.send(());
            Some(rx)
        };
        assert_eq!(s.wait(&rx, ask), Some(7));
        assert!(told.is_empty());
    }

    #[test]
    fn a_daemon_that_stands_still_is_said_until_it_answers() {
        let (s, told) = Silence::with(10 * MS, 10 * MS);
        let (tx, rx) = channel();
        let (ping, answers) = channel();
        let answers = std::cell::RefCell::new(Some(answers));
        let daemon = thread::spawn(move || {
            assert_eq!(told.recv_blocking(), Ok(true));
            assert!(told.is_empty());
            let _ = tx.send(7);
            let _ = ping.send(());
            assert_eq!(told.recv_blocking(), Ok(false));
        });
        assert_eq!(s.wait(&rx, || answers.borrow_mut().take()), Some(7));
        assert!(daemon.join().is_ok());
    }

    #[test]
    fn a_lost_connection_ends_the_wait() {
        let (s, _told) = Silence::with(10 * MS, 10 * MS);
        let (tx, rx) = channel::<()>();
        drop(tx);
        assert_eq!(s.wait(&rx, || None::<Receiver<()>>), None);
    }
}
