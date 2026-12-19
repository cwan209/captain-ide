//! Model trials (§21): one task, several model × effort variants, compared on the same bar.

pub mod cleanup;
pub mod pick;
pub mod service;
pub mod stats;

pub use service::TrialPicks;
