//! Light or dark. Dark unless the person picks otherwise: the terminals are dark (as Claude Code
//! is), and a light frame around them looked wrong (Luke 12/20). The choice lives in
//! `<captain home>/desktop-appearance.json`; `System` follows macOS, also when it changes while
//! the app runs. Every colour already comes from the theme through [`super::tone::Tone`], so
//! switching the theme is all a page needs.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Appearance {
    #[default]
    Dark,
    Light,
    System,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    appearance: Appearance,
}

#[must_use]
pub fn path(captain_home: &Path) -> PathBuf {
    captain_home.join("desktop-appearance.json")
}

/// A missing or unreadable file means the default, dark.
#[must_use]
pub fn load(file: &Path) -> Appearance {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Saved>(&t).ok())
        .map_or_else(Appearance::default, |s| s.appearance)
}

/// Best effort: a read-only home only costs the next start the choice.
pub fn save(file: &Path, appearance: Appearance) {
    if let Ok(text) = serde_json::to_string(&Saved { appearance }) {
        let tmp = file.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod paint {
    use std::path::PathBuf;

    use gpui_kit::component::{Theme, ThemeMode};
    use gpui_kit::{App, Global, Window};

    use super::{Appearance, load, save};

    /// The person's choice and where it is kept.
    struct Choice {
        current: Appearance,
        file: PathBuf,
    }

    impl Global for Choice {}

    /// Reads the saved choice and applies it. Call after `gpui_kit::init`, which starts light.
    pub fn install(file: PathBuf, cx: &mut App) {
        let current = load(&file);
        cx.set_global(Choice { current, file });
        apply(current, None, cx);
    }

    /// The choice in effect; the default before [`install`] (headless tests).
    #[must_use]
    pub fn current(cx: &App) -> Appearance {
        cx.try_global::<Choice>()
            .map_or_else(Appearance::default, |c| c.current)
    }

    /// Switches every window now and keeps the choice for the next start.
    pub fn set(appearance: Appearance, cx: &mut App) {
        if let Some(c) = cx.try_global::<Choice>() {
            save(&c.file, appearance);
        }
        if cx.has_global::<Choice>() {
            cx.global_mut::<Choice>().current = appearance;
        }
        apply(appearance, None, cx);
    }

    /// macOS switched between light and dark: followed only when the choice is `System`.
    pub fn system_changed(window: &mut Window, cx: &mut App) {
        if current(cx) == Appearance::System {
            apply(Appearance::System, Some(window), cx);
        }
    }

    fn apply(appearance: Appearance, window: Option<&mut Window>, cx: &mut App) {
        match appearance {
            Appearance::Dark => Theme::change(ThemeMode::Dark, window, cx),
            Appearance::Light => Theme::change(ThemeMode::Light, window, cx),
            Appearance::System => Theme::sync_system_appearance(window, cx),
        }
        crate::ui::syntax::tune(cx);
    }
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use paint::{current, install, set, system_changed};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_dark_and_round_trips() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let f = path(dir.path());
        assert_eq!(load(&f), Appearance::Dark);
        for a in [Appearance::Light, Appearance::System, Appearance::Dark] {
            save(&f, a);
            assert_eq!(load(&f), a);
        }
        std::fs::write(&f, "{\"appearance\":\"sepia\"}").unwrap_or(());
        assert_eq!(load(&f), Appearance::Dark);
    }
}
