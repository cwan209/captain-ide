//! The adapter for the Codex CLI (TECH_DESIGN §7.6). Measured with codex-cli 0.180.0.

pub mod hooks;
mod instructions;
pub mod launch;
pub mod permissions;
mod toml;

pub use launch::is_codex_model;
