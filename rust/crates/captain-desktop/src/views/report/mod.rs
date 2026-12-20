//! The task page's 报告 tab (line E): `task.report` for the selected task and its subtree, shown
//! as a time axis with a lane per run instead of the TUI's text. The data side (here) is
//! platform-free; the GPUI view joins it once the app frame's page contract is in.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod chart;
pub mod fmt;
pub mod model;
pub mod summary;
pub mod timeline;

#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod tests;
