//! A daemon call a page wants made. Pages decide calls here, platform-free; the store (line F)
//! makes them, so page logic is tested without a daemon.

use crate::tf;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq)]
pub struct Call {
    pub method: &'static str,
    pub params: Value,
    /// The person already confirmed a destructive call in the page (the daemon's `--yes`).
    pub confirmed: bool,
}

impl Call {
    #[must_use]
    pub const fn new(method: &'static str, params: Value) -> Self {
        Self {
            method,
            params,
            confirmed: false,
        }
    }

    #[must_use]
    pub const fn confirmed(mut self) -> Self {
        self.confirmed = true;
        self
    }
}

/// A failed call in one line for the page: what was being done, the daemon's message and hint.
/// The client's own English for a missing daemon is not for the person (TUI #264).
#[must_use]
pub fn failed(label: &str, e: &captain_protocol::CaptainError) -> String {
    if e.code() == captain_protocol::ErrorCode::DaemonUnavailable {
        return tf!(
            "{label}失败：没连上 Captain 后台，连上后再试",
            "{label} failed: not connected to the Captain daemon; try again once connected"
        );
    }
    match &e.body.hint {
        Some(h) => tf!(
            "{label}失败：{}（{h}）",
            "{label} failed: {} ({h})",
            e.body.message
        ),
        None => tf!("{label}失败：{}", "{label} failed: {}", e.body.message),
    }
}
