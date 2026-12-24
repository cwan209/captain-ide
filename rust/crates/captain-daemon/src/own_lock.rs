//! The lock around a domain's own state. Whoever holds it must not call the store: others, such as
//! listeners for committed events, take it while they hold the store, and the two then wait for each
//! other for good (12/24: the daemon answered nothing until it was killed). Debug builds, so all
//! tests, stop at the first such call, even when nobody else happens to be there.

use std::cell::Cell;
use std::ops::{Deref, DerefMut};
use std::sync::{Mutex, MutexGuard, PoisonError};

thread_local! {
    static HELD: Cell<usize> = const { Cell::new(0) };
}

#[derive(Debug)]
pub struct OwnGuard<'a, T>(MutexGuard<'a, T>);

pub fn lock<T>(m: &Mutex<T>) -> OwnGuard<'_, T> {
    // A panic while holding one leaves plain data behind; keep serving.
    let guard = m.lock().unwrap_or_else(PoisonError::into_inner);
    HELD.set(HELD.get().saturating_add(1));
    OwnGuard(guard)
}

/// Before each call to the store. A panic would end only the task it is in, and the black-box suite
/// stayed green over it: the whole daemon stops.
pub fn check_not_held() {
    if !cfg!(debug_assertions) || HELD.get() == 0 {
        return;
    }
    let at = std::backtrace::Backtrace::force_capture();
    tracing::error!(%at, "store called while a domain's lock is held");
    stop();
}

#[cfg(not(test))]
fn stop() {
    std::process::abort();
}

#[cfg(test)]
fn stop() {
    panic!("store called while a domain's lock is held");
}

impl<T> Deref for OwnGuard<'_, T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.0
    }
}

impl<T> DerefMut for OwnGuard<'_, T> {
    fn deref_mut(&mut self) -> &mut T {
        &mut self.0
    }
}

impl<T> Drop for OwnGuard<'_, T> {
    fn drop(&mut self) {
        HELD.set(HELD.get().saturating_sub(1));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{runtime, store};

    #[test]
    #[should_panic(expected = "store called while")]
    fn the_store_is_not_called_with_the_lock_held() {
        let store = store(&runtime());
        let state = Mutex::new(0);
        let _held = lock(&state);
        let _ = store.query(captain_core::Core::last_seq);
    }

    #[test]
    fn the_lock_may_be_taken_under_the_store_and_the_store_after_it() {
        let store = store(&runtime());
        let state = Mutex::new(0);
        store
            .query(|_| {
                *lock(&state) += 1;
                Ok(())
            })
            .unwrap();
        store.query(captain_core::Core::last_seq).unwrap();
    }
}
