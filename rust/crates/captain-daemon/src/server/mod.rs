//! The protocol v1 servers: the Unix control socket now, the browser shell's WebSocket later.

pub mod connection;
pub mod socket;

pub use connection::{ConnectionOptions, serve_connection};
