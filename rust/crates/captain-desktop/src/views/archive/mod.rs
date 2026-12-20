//! Archived main tasks with their trees (TUI `^b h`): restore, or delete for good after a dry run.

pub mod model;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
