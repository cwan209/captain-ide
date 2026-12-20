//! A daemon call a page wants made. Pages decide calls here, platform-free; the store (line F)
//! makes them, so page logic is tested without a daemon.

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
