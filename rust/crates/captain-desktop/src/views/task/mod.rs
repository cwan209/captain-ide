//! The task page (line P): tree list, terminal, links, and the task menu every page shares.
//! The data modules are platform-free; the GPUI views build where `app` does.

pub mod detail;
pub mod menu;
pub mod rows;

#[cfg(test)]
pub(crate) mod fixtures;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod detail_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod tree_list;
