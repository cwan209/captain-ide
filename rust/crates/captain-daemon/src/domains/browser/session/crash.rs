//! A page can crash (out of memory, a fault of Chrome). Its tab stays, but answers nothing: each command
//! waited 30 s, and `browser open` then said that it had opened "about:blank".

use captain_protocol::{CaptainError, ErrorCode};

use super::{Session, Tab, err};
use crate::domains::browser::cdp::CdpEvent;

fn crashed(tab: &Tab) -> CaptainError {
    err(
        ErrorCode::Conflict,
        format!("the page in {} crashed", tab.id),
    )
    .with_hint("capi browser reload or goto starts it again")
}

impl Session {
    pub(super) fn on_crash(&self, ev: &CdpEvent) {
        let mut s = self.lock();
        let tab = s
            .tabs
            .values_mut()
            .find(|t| Some(t.session.as_str()) == ev.session.as_deref());
        if let Some(t) = tab {
            tracing::warn!(root = %self.root, tab = %t.id, "browser page crashed");
            t.crashed = true;
        }
        drop(s);
        self.changed.notify_waiters();
    }

    pub(super) fn not_crashed(&self, session: &str) -> Result<(), CaptainError> {
        let s = self.lock();
        let tab = s.tabs.values().find(|t| t.session == session && t.crashed);
        tab.map_or(Ok(()), |t| Err(crashed(t)))
    }

    /// Chrome starts a crashed page again when it is sent somewhere or reloaded.
    pub(super) fn revive(&self, id: &str) {
        if let Some(t) = self.lock().tabs.get_mut(id) {
            t.crashed = false;
        }
    }

    /// Ends when the page crashes, for a call that would wait for it in vain.
    pub(super) async fn crash_of(&self, session: Option<&str>) -> CaptainError {
        loop {
            let changed = self.changed.notified();
            if let Some(Err(e)) = session.map(|s| self.not_crashed(s)) {
                return e;
            }
            changed.await;
        }
    }
}

#[cfg(test)]
mod tests;
