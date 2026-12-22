//! The left sidebar: Home, the main tasks with the current one unfolded,
//! and the entries at the bottom. Platform-free state here; the GPUI view draws it.

pub mod rollup;
pub mod rows;
pub mod unseen;

#[cfg(test)]
mod tests;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod menu;
