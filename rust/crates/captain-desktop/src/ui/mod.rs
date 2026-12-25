//! Shared pieces every page uses: light or dark ([`appearance`]), Chinese or English
//! ([`language`]), how large text is ([`text_size`]), colour meanings ([`tone`]), code and bullets in short texts ([`marks`]),
//! code colours (`syntax`), things that move (`motion`, Quoll's face in `quoll`), the
//! mark of a state (`status_ring`), progress bars (`progress`), right-click menus ([`menu`]) and buttons, cards, rows and empty states (`parts`), scroll bars (`scroll`), the app's own small files ([`saved`]).

pub mod activity;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod activity_mark;
pub mod appearance;
pub mod diagram;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod diff_mode;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod draft;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod file_drop;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod grip;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod kept;
#[cfg(test)]
mod lang_scan;
pub mod language;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod launch;
#[cfg(test)]
mod launch_scan;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod markdown;
pub mod marks;
pub mod meant;
pub mod menu;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod motion;
#[cfg(test)]
mod motion_scan;
pub mod nesting;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod open_path;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod parts;
pub mod paths;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod pictures;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod progress;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod quoll;
pub mod saved;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod scroll;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod status_ring;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod syntax;
pub mod text_size;
pub mod tone;
#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub mod typing;

/// The monospace family for code and plain text files: the theme's, which gpui-kit checks is
/// installed (its diff view uses it too). macOS has no font named "monospace": asking for that
/// name falls back to a proportional face.
#[cfg(any(target_os = "macos", captain_desktop_linux))]
#[must_use]
pub fn mono(cx: &gpui_kit::App) -> gpui_kit::SharedString {
    use gpui_kit::component::ActiveTheme as _;
    cx.theme().mono_font_family.clone()
}
