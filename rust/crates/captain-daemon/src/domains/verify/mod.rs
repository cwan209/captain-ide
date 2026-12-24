//! task.verify (§13): the person's verify.commands, then a read-only verifier.

pub mod in_flight;
pub mod language;
mod plain;
pub mod service;
pub mod shell;
pub mod uncommitted;

pub use service::Verify;
pub(crate) use service::reworded_since;

use crate::config::DaemonConfig;

/// The verifier's model (`CAPTAIN_VERIFIER_MODEL`, default haiku); plan checkers use it too.
#[must_use]
pub fn verifier_model(cfg: &DaemonConfig) -> String {
    cfg.var("CAPTAIN_VERIFIER_MODEL")
        .unwrap_or("haiku")
        .to_owned()
}
