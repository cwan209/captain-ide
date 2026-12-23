//! How wide the person dragged the sidebar: kept in `<captain home>/desktop-sidebar.json` and
//! reused at the next start. 240 px cut subtask titles short once waits and progress follow them
//! (Mac mini check of #721): 264 px to begin with, and the person picks. Platform-free.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT: f32 = 264.0;
pub const MIN: f32 = 180.0;
/// Past this the page has too little room for a terminal beside the detail column.
pub const MAX: f32 = 520.0;

#[derive(Serialize, Deserialize)]
struct Saved {
    width: f32,
}

#[must_use]
pub fn path(captain_home: &Path) -> PathBuf {
    captain_home.join("desktop-sidebar.json")
}

/// A width the frame can use: garbage falls back to the default, the rest is held in bounds.
#[must_use]
pub fn clamp(width: f32) -> f32 {
    if width.is_finite() {
        width.clamp(MIN, MAX)
    } else {
        DEFAULT
    }
}

/// A missing or unreadable file means the default.
#[must_use]
pub fn load(file: &Path) -> f32 {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Saved>(&t).ok())
        .map_or(DEFAULT, |s| clamp(s.width))
}

/// Best effort: a read-only home only costs the next start the width.
pub fn save(file: &Path, width: f32) {
    if let Ok(text) = serde_json::to_string(&Saved {
        width: clamp(width),
    }) {
        let tmp = file.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}

/// Where the running app keeps the width. Tests install none, so they never write a file.
#[cfg(any(target_os = "macos", captain_desktop_linux))]
#[derive(Debug)]
pub struct File(pub PathBuf);

#[cfg(any(target_os = "macos", captain_desktop_linux))]
impl gpui_kit::Global for File {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_holds_widths_in_bounds() {
        let dir = std::env::temp_dir().join(format!("captain-desktop-sw-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = path(&dir);
        assert_eq!(load(&f), DEFAULT);
        save(&f, 300.0);
        assert_eq!(load(&f), 300.0);
        save(&f, 5000.0);
        assert_eq!(load(&f), MAX);
        std::fs::write(&f, "not json").unwrap_or(());
        assert_eq!(load(&f), DEFAULT);
        assert_eq!(clamp(10.0), MIN);
        assert_eq!(clamp(f32::NAN), DEFAULT);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
