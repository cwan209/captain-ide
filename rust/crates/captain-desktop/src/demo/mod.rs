//! G0-b demo window: the gpui-kit pieces the desktop app depends on, one tab each.
//! Plan comments (Markdown selection -> source range -> highlight) and a side-by-side diff. The
//! task tree moved to the real view (`views/tree`).
pub mod comments;
pub mod sample;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod app;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod diff;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod plan;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod tone;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use app::{DemoApp, Page, open, run};
