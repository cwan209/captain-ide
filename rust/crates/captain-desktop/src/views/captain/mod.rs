//! The Captain panel on the right: Captain's real terminal (line T's pane, direct input), an input
//! box under it, and a title with its state, model, context and today's spend.

pub mod attach;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod avatar;
pub mod chat;
mod commands;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod draft;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod input_box;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod links;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod list;
pub mod made;
pub mod marks;
pub mod mention;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod mode;
pub mod pages;
mod path_links;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod picker;
mod quiet;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod quote;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod read_again;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod recall;
pub mod refs;
pub mod rich;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod run_block;
pub mod title;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod tray;
pub mod trust;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod bubbles;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;
