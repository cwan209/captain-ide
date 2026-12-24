//! The task page (line P): terminal, detail, links, and the task menu every page shares.
//! The data modules are platform-free; the GPUI views build where `app` does.

pub mod detail;
pub mod editor;
pub mod files;
pub mod forms;
pub mod leftovers;
pub mod links;
pub mod menu;
pub mod pick;
pub mod pr_track;
pub mod prs;
pub mod replay;
pub mod repo;
pub mod requests;
pub mod rows;
pub mod sequence;
pub mod shipped;
pub mod side_width;
pub mod still_ships;
pub mod talk;
pub mod verdicts;

#[cfg(test)]
pub(crate) mod fixtures;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod detail_card;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod detail_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod empty;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod files_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod form_state;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod forms_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod leftovers_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod links_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod prs_buttons;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod prs_failed;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod prs_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod repo_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod run;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod shells;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod still_ships_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod talk_view;
