//! Home: the Needs-you cards (from [`crate::views::asks`]) above the table of main tasks.

pub mod table;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;
