//! The task page's 报告 tab (line E): `task.report` for the selected task and its subtree, shown
//! as a time axis with a lane per run instead of the TUI's text. The data side (here) is
//! platform-free; the GPUI view joins it once the app frame's page contract is in.

pub mod fmt;
pub mod model;

#[cfg(test)]
mod tests;
