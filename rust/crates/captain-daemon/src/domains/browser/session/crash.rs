//! A page can crash (out of memory, a fault of Chrome). Its tab stays, but answers nothing: each command
//! waited 30 s, and `browser open` then said that it had opened "about:blank".

use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::json;

use super::{Control, Session, Tab, err};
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

    /// A page whose script never ends takes no new address either: it is stopped first.
    pub(super) async fn unstick(&self, id: &str, session: &str) {
        if !self.cdp.is_silent(session) {
            return;
        }
        tracing::warn!(root = %self.root, tab = id, "browser page does not answer: stopping it");
        self.cdp.send("Page.crash", json!({}), Some(session));
        let crashed = self.crash_of(Some(session));
        let _ = tokio::time::timeout(Duration::from_secs(3), crashed).await;
        self.revive(id);
    }

    /// Whether a new tab that never ran is Chrome's fault: no other page says anything either. Not
    /// while the person drives: a question of a page may hold it.
    pub async fn is_sick(&self) -> bool {
        if self.control() == Control::User {
            return false;
        }
        let pages: Vec<String> = self
            .lock()
            .tabs
            .values()
            .map(|t| t.session.clone())
            .collect();
        let answers = pages.iter().map(|s| self.cdp.page_answers(s));
        !futures_util::future::join_all(answers)
            .await
            .contains(&true)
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
