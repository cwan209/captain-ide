//! Box-and-line task tree drawn on a GPUI canvas (gpui-kit has only a list-style tree).
pub mod edit;
pub mod layout;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod view;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use view::TreePanel;
