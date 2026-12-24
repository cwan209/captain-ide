//! captaind, the Captain daemon (docs/proposals/V2-RUST.md §4, §12): protocol v1 servers,
//! dispatcher, permissions, event streaming and the domain framework business domains plug into.
//!
//! Wiring: build a [`Runtime`], plug core's event log and scope lookups into it, add domains to a
//! [`Daemon`], then [`Daemon::serve`]. `capi daemon run` calls [`run_foreground`].

pub mod archiving;
pub mod bus;
pub mod caller;
pub mod clock;
pub mod config;
pub mod daemon;
pub mod dispatch;
pub mod domain;
pub mod domains;
pub mod events;
pub mod files;
pub mod mcp;
mod open_files;
pub mod own_lock;
pub mod permissions;
pub mod run_control;
pub mod runtime;
pub mod server;
pub mod store;
pub mod supervisor;
pub mod terminal;
#[cfg(test)]
pub(crate) mod testkit;
pub mod tokens;
pub mod web;

pub use caller::{Caller, CallerRun};
pub use config::DaemonConfig;
pub use daemon::{Bound, Daemon, Outcome, assemble, run_foreground};
pub use domain::{BoxFuture, Call, CallOptions, Domain, Registry};
pub use runtime::{Phase, RunRegistry, Runtime};
