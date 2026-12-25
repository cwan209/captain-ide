//! The adapter for Gemini, through Google's Antigravity CLI (`agy`): the Gemini CLI itself takes no
//! personal account since 6/2026. Measured with agy 1.6.4.

pub mod hooks;
mod instructions;
pub mod launch;
pub mod log;
mod permissions;
pub mod price;

pub use launch::is_gemini_model;

/// Heads what the person did not write: agy takes every message for theirs.
pub(crate) const RELAYED: &str = "[from Quoll, not typed by the person]";
