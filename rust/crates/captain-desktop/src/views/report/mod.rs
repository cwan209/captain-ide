//! The task page's 报告 tab (line E): `task.report` for the selected task and its subtree, shown
//! as a time axis with a lane per run instead of the TUI's text. Data and layout are
//! platform-free; `chart`/`page` are the GPUI side.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod chart;
pub mod costs;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod costs_view;
pub mod fmt;
pub mod ledger;
pub mod list;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod list_view;
pub mod model;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
pub mod summary;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod summary_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod table;
pub mod timeline;
pub mod tips;

#[cfg(test)]
mod layout_tests;
#[cfg(test)]
mod ledger_tests;
#[cfg(test)]
mod list_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod tips_tests;
