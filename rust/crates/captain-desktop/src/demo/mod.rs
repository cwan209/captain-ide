//! G0-b demo window: the gpui-kit pieces the desktop app depends on, one tab each.
//! Plan comments (Markdown selection -> source range -> highlight), side-by-side diff, and a
//! box-and-line task tree with right-click menus.
pub mod comments;
pub mod sample;
pub mod tree;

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
