//! Needs you: the cards for what waits on the person, on Home and on a task's page. Platform-free:
//! a card is data (what to show, which buttons, what each one calls); the GPUI view only draws it.

mod buttons;
pub mod card;
pub mod choices;
pub mod daemon_text;
pub mod keys;
pub mod pr_names;
pub mod quiet;
pub mod to_review;
pub mod verdict;
pub mod wording;

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod body;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod draw;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod held;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod in_view;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod left;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod page;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod review_line;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod texts;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod tray;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod view;
