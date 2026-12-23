//! How large the app's text is: ⌘+ / ⌘- or the 显示 menu (Luke 12/22: nothing could change it). The
//! choice lives in `<captain home>/desktop-text-size.json`. gpui-kit makes `Theme::font_size` every
//! window's rem size, and pages size their text in rems, so changing the theme is all it takes.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Percent of the normal size, smallest first.
const STEPS: [u16; 6] = [80, 90, 100, 110, 125, 140];
pub const NORMAL: u16 = 100;

#[derive(Serialize, Deserialize)]
struct Saved {
    percent: u16,
}

#[must_use]
pub fn path(captain_home: &Path) -> PathBuf {
    captain_home.join("desktop-text-size.json")
}

/// A missing or unreadable file, or a size the app does not offer, means the normal size.
#[must_use]
pub fn load(file: &Path) -> u16 {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Saved>(&t).ok())
        .map(|s| s.percent)
        .filter(|p| STEPS.contains(p))
        .unwrap_or(NORMAL)
}

/// Best effort: a read-only home only costs the next start the choice.
pub fn save(file: &Path, percent: u16) {
    if let Ok(text) = serde_json::to_string(&Saved { percent }) {
        let tmp = file.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}

/// The next size up; the largest stays.
#[must_use]
pub fn larger(now: u16) -> u16 {
    STEPS.into_iter().find(|s| *s > now).unwrap_or(now)
}

/// The next size down; the smallest stays.
#[must_use]
pub fn smaller(now: u16) -> u16 {
    STEPS.into_iter().rev().find(|s| *s < now).unwrap_or(now)
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
mod apply {
    use std::path::PathBuf;

    use gpui_kit::component::Theme;
    use gpui_kit::{App, Global, Window, px};

    use super::{NORMAL, load, save};

    /// gpui-kit's own sizes, which are 100 %: one rem, and code in editors and diffs.
    const REM: f32 = 16.;
    const CODE: f32 = 13.;

    /// The person's choice and where it is kept.
    struct Choice {
        percent: u16,
        file: PathBuf,
    }

    impl Global for Choice {}

    /// Reads the saved choice and applies it. Call after `gpui_kit::init`.
    pub fn install(file: PathBuf, cx: &mut App) {
        let percent = load(&file);
        cx.set_global(Choice { percent, file });
        apply(percent, cx);
    }

    /// The choice in effect; the normal size before [`install`] (headless tests).
    #[must_use]
    pub fn current(cx: &App) -> u16 {
        cx.try_global::<Choice>().map_or(NORMAL, |c| c.percent)
    }

    /// Resizes every window now and keeps the choice for the next start.
    pub fn set(percent: u16, cx: &mut App) {
        if cx.has_global::<Choice>() {
            let choice = cx.global_mut::<Choice>();
            choice.percent = percent;
            save(&choice.file, percent);
        }
        apply(percent, cx);
    }

    /// How large text is in this window, 1 at the normal size: for what is not measured in rems.
    #[must_use]
    pub fn scale(window: &Window) -> f32 {
        f32::from(window.rem_size()) / REM
    }

    fn apply(percent: u16, cx: &mut App) {
        let scale = f32::from(percent) / 100.;
        Theme::update(cx, |theme| {
            theme.font_size = px(REM * scale);
            theme.mono_font_size = px(CODE * scale);
        });
    }
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
pub use apply::{current, install, scale, set};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn defaults_to_normal_and_round_trips() {
        let dir = tempfile::tempdir().unwrap_or_else(|e| panic!("{e}"));
        let f = path(dir.path());
        assert_eq!(load(&f), NORMAL);
        for p in STEPS {
            save(&f, p);
            assert_eq!(load(&f), p);
        }
        // A size that would leave the app unreadable, with no way to see the menu for it.
        std::fs::write(&f, "{\"percent\":3}").unwrap_or(());
        assert_eq!(load(&f), NORMAL);
    }

    #[test]
    fn steps_stop_at_both_ends() {
        assert_eq!(larger(NORMAL), 110);
        assert_eq!(smaller(NORMAL), 90);
        assert_eq!(larger(140), 140);
        assert_eq!(smaller(80), 80);
    }
}
