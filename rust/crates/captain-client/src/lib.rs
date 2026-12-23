//! Client side of protocol v1 (docs/PROTOCOL.md, TECH_DESIGN §9.1): the control connection
//! (hello/welcome, req/res, sub/evt) and terminal connections (attach, binary frames).
//!
//! Blocking std I/O with one reader thread per connection: `capi` makes one call and exits, and the
//! panels want plain channels, so an async runtime would cost start-up time for nothing.

pub mod control;
pub mod editor;
pub mod env;
pub mod report;
pub mod settings;
pub mod terminal;

pub use control::{CallOptions, ClientOptions, Connection, Subscription, start_failure};
pub use env::{Credential, Env};
pub use terminal::{TermEvent, TerminalConnection};

/// Shown with every `daemon_unavailable`: what a person or an agent should do about it.
/// `capi daemon start` is launchd's, so elsewhere it only answered that it needs a Mac.
pub const UNAVAILABLE_HINT: &str = if cfg!(target_os = "macos") {
    "start it with `capi daemon start` (or check CAPTAIN_HOME); agents should report this and stop"
} else {
    "start it with `capi daemon run`, which stays in that terminal (or check CAPTAIN_HOME); agents should report this and stop"
};
