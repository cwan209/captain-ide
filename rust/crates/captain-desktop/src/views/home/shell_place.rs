//! Whether Home's terminal is open and how tall it is: kept in `<captain home>/desktop-terminal.json`
//! so the next start looks like the last one. Platform-free.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT: f32 = 300.0;
/// Room for the bar and a few lines.
pub const MIN: f32 = 120.0;
/// The share of the window it may take: Captain above it stays usable.
pub const SHARE: f32 = 0.75;
/// What Captain keeps above it, title bar included: in a 600 px window three quarters hid the box
/// where you write to Captain (Mac mini, 12/23).
pub const KEEP: f32 = 360.0;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Place {
    pub open: bool,
    pub height: f32,
}

impl Default for Place {
    fn default() -> Self {
        Self {
            open: false,
            height: DEFAULT,
        }
    }
}

#[must_use]
pub fn path(captain_home: &Path) -> PathBuf {
    captain_home.join("desktop-terminal.json")
}

/// `height` as it can be shown in a window `window` tall.
#[must_use]
pub fn fit(height: f32, window: f32) -> f32 {
    let height = if height.is_finite() { height } else { DEFAULT };
    height.min(window * SHARE).min(window - KEEP).max(MIN)
}

/// A missing or unreadable file means the default.
#[must_use]
pub fn load(file: &Path) -> Place {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Best effort: a read-only home only costs the next start the size.
pub fn save(file: &Path, place: Place) {
    if let Ok(text) = serde_json::to_string(&place) {
        let tmp = file.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}

/// Where the running app keeps it. Tests install none, so they never write a file.
#[cfg(any(target_os = "macos", captain_desktop_linux))]
#[derive(Debug)]
pub struct File(pub PathBuf);

#[cfg(any(target_os = "macos", captain_desktop_linux))]
impl gpui_kit::Global for File {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn it_comes_back_as_it_was_left() {
        let dir = tempfile::tempdir().unwrap();
        let f = path(dir.path());
        assert_eq!(load(&f), Place::default());
        let place = Place {
            open: true,
            height: 410.0,
        };
        save(&f, place);
        assert_eq!(load(&f), place);
        std::fs::write(&f, "not json").unwrap();
        assert_eq!(load(&f), Place::default());
    }

    #[test]
    fn a_height_leaves_captain_room_and_never_vanishes() {
        assert!((fit(300.0, 800.0) - 300.0).abs() < 0.1);
        assert!((fit(2000.0, 1600.0) - 1200.0).abs() < 0.1);
        assert!((fit(482.0, 600.0) - 240.0).abs() < 0.1);
        assert!((fit(5.0, 800.0) - MIN).abs() < 0.1);
        assert!((fit(f32::NAN, 800.0) - DEFAULT).abs() < 0.1);
    }
}
