//! Shared pieces every page uses: colour meanings ([`tone`]), status shapes ([`status`]),
//! right-click menus ([`menu`]) and buttons, cards, rows and empty states (`parts`).

pub mod menu;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod parts;
pub mod status;
pub mod tone;
