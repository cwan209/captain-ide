//! What the desktop app knows of the daemon: the cached state pages read ([`model`]), kept in step
//! with captaind over its event stream ([`live`]), behind one GPUI entity ([`Store`]).

pub mod live;
pub mod model;
pub mod notice;
pub mod order;
pub mod picks;
mod shell_env;
pub mod silence;
pub mod start;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod handle;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use handle::{Changed, FakeCall, Store};
