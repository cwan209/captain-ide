//! Captain.app (docs: /mnt/project-files/desktop/DESKTOP-PLAN.md §3). Platform-free logic (key
//! encoding, the cell model the painter reads) builds everywhere so Linux CI tests it; the GPUI views
//! build on macOS, or on Linux with `--cfg captain_desktop_linux`.

pub mod store;
pub mod term;
pub mod views;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod app;

pub mod views;
