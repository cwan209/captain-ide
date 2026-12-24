//! The daemon's local HTTP port (`CAPTAIN_WEB_PORT`, §22.6): the connectors' sign-in redirect, the
//! agents' MCP proxy and Captain's MCP server. It opens before the domains start.

mod listen;
pub mod mcp_route;
pub mod server;

pub use listen::listen;
pub use server::{WebDeps, start_web};
