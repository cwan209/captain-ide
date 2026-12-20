//! The terminal pane: a daemon run's raw pty bytes, parsed by `captain_mux::screen::Screen`, painted
//! cell by cell. The painter and keyboard are ours (alacritty has no kitty encoder; Zed's are GPL).

pub mod boxes;
pub mod cells;
pub mod holder;
pub mod keys;
pub mod link;
pub mod mouse;
pub mod palette;
pub mod perf;
pub mod search;
pub mod source;
pub mod split;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod paint;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod pane;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod splits;
