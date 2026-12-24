//! Home: Captain's panel and the Needs-you cards (from [`crate::views::asks`]); tasks are in the
//! sidebar. Along the bottom, the person's own terminal.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod beside;
pub mod beside_width;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod quit;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod shell;
pub mod shell_place;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;
