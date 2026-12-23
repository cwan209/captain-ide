//! Marks in front of a permission card's summary. Adapters write them, the daemon and the app read
//! them back, so they belong to no single agent program. On the summary line, so one-line lists
//! still show them.

/// A command asks to run without its sandbox.
pub const OUTSIDE_SANDBOX: &str = "⚠ OUTSIDE SANDBOX · ";

/// A sandboxed command asks to reach hosts its sandbox blocks.
pub const NEW_HOSTS: &str = "⚠ NEW HOSTS · ";
