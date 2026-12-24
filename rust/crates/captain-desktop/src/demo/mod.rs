//! G0-b demo window: the gpui-kit pieces the desktop app depends on, one tab each.
//! The real plan review page over a fake store, and a side-by-side diff. The
//! task tree moved to the real view (`views/tree`).
pub mod sample;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod app;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod diff;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod plan;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod shop;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use app::{DemoApp, Page, open, run};
