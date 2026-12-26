//! task.verify (§13): the person's verify.commands, then a read-only verifier.

pub mod in_flight;
pub mod language;
mod plain;
pub mod service;
pub mod shell;
pub mod uncommitted;

pub use service::Verify;
pub(crate) use service::{has_no_verdict, reworded_since};

use crate::config::DaemonConfig;

/// The verifier's model (`CAPTAIN_VERIFIER_MODEL`, default haiku).
#[must_use]
pub fn verifier_model(cfg: &DaemonConfig) -> String {
    cfg.var("CAPTAIN_VERIFIER_MODEL")
        .unwrap_or("haiku")
        .to_owned()
}

/// The model of a check where a mistake costs a lot (`service/careful.rs`): `CAPTAIN_VERIFIER_MODEL`
/// when it is set, else sonnet, and opus for the `last` one of a tree. Of the engine of a photo
/// library with a known fault, two checks each (12/26): haiku never found it, sonnet and opus always,
/// for $0.15, $0.68 and $1.25 a check. Of the whole library only opus was tried, and found it.
#[must_use]
pub fn careful_model(cfg: &DaemonConfig, last: bool) -> String {
    let usual = if last { "opus" } else { "sonnet" };
    cfg.var("CAPTAIN_VERIFIER_MODEL")
        .unwrap_or(usual)
        .to_owned()
}

/// The plan checker's model: `CAPTAIN_VERIFIER_MODEL` when it is set, else opus. On two real plans
/// with six known surprises, three checks each (12/25), opus reported 16 of 18, sonnet 8 and haiku 4;
/// haiku's other findings were mostly wrong. It costs about $0.37 a plan and is read once.
#[must_use]
pub fn plan_checker_model(cfg: &DaemonConfig) -> String {
    cfg.var("CAPTAIN_VERIFIER_MODEL")
        .unwrap_or("opus")
        .to_owned()
}
