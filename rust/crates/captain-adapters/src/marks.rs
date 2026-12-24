//! Marks in front of a permission card's summary. Adapters write them, the daemon and the app read
//! them back, so they belong to no single agent program. On the summary line, so one-line lists
//! still show them.

/// A command asks to run without its sandbox.
pub const OUTSIDE_SANDBOX: &str = "⚠ OUTSIDE SANDBOX · ";

/// A command that nothing lets run by itself, such as one auto mode stopped, asks to run where it is.
pub const STOPPED: &str = "⚠ NEEDS YOUR YES · ";

/// The marks of a command, which one yes can allow for the whole task.
pub const COMMANDS: [&str; 2] = [OUTSIDE_SANDBOX, STOPPED];

/// A sandboxed command asks to reach hosts its sandbox blocks.
pub const NEW_HOSTS: &str = "⚠ NEW HOSTS · ";
