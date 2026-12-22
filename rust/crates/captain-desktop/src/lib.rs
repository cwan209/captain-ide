//! Captain.app (docs: /mnt/project-files/desktop/DESKTOP-PLAN.md §3). Platform-free logic (key
//! encoding, the cell model the painter reads, routes, the store's model, pages' data layers)
//! builds everywhere so Linux CI tests it; the GPUI views build on macOS, or on Linux with
//! `--cfg captain_desktop_linux`.

pub mod app;
pub mod demo;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod problems;
pub mod store;
pub mod term;
pub mod ui;
pub mod views;
