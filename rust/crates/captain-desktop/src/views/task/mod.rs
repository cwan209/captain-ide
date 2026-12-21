//! The task page (line P): tree list, terminal, links, and the task menu every page shares.
//! The data modules are platform-free; the GPUI views build where `app` does.

pub mod detail;
pub mod forms;
pub mod links;
pub mod menu;
pub mod pick;
pub mod replay;
pub mod rows;
pub mod sequence;
pub mod shipped;

#[cfg(test)]
pub(crate) mod fixtures;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod detail_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod empty;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod forms_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod links_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod run;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod tree_list;
