//! The task page's 评测 tab (line E, TECH_DESIGN §21): a leaf's model trials side by side,
//! Eval launches with their estimate, diffs between variants, pick, stats. Rules and data are
//! platform-free (Linux CI tests them); `page`/`view` are the GPUI side.

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod baseline;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod cards;
pub mod diff;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod diffview;
pub mod head;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod kept;
pub mod labels;
pub mod launch;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod leaves;
pub mod model;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
pub mod race;
mod reply;
pub mod req;
pub mod said;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod start;
pub mod state;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod view;
pub mod waits;

#[cfg(test)]
mod diff_tests;
#[cfg(test)]
mod head_tests;
#[cfg(test)]
mod launch_tests;
#[cfg(all(test, any(target_os = "macos", captain_desktop_linux)))]
mod page_tests;
#[cfg(test)]
mod race_tests;
#[cfg(test)]
mod req_tests;
#[cfg(test)]
mod state_tests;
#[cfg(test)]
mod tests;
