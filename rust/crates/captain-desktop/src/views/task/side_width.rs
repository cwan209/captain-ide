//! How wide the task page's right column (detail + links) is: the person drags its edge, and the
//! width is kept in `<captain home>/desktop-task-side.json` for every task page and the next start
//! (Luke 12/21: 280 px made a long brief a long scroll). Platform-free.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const DEFAULT: f32 = 280.0;
pub const MIN: f32 = 220.0;
pub const MAX: f32 = 640.0;

#[derive(Debug, Serialize, Deserialize)]
struct Saved {
    width: f32,
}

#[must_use]
pub fn path(captain_home: &Path) -> PathBuf {
    captain_home.join("desktop-task-side.json")
}

/// The saved width, kept inside [`MIN`]..=[`MAX`]; [`DEFAULT`] when none was saved or it is garbage.
#[must_use]
pub fn load(file: &Path) -> f32 {
    std::fs::read_to_string(file)
        .ok()
        .and_then(|t| serde_json::from_str::<Saved>(&t).ok())
        .map(|s| s.width)
        .filter(|w| w.is_finite())
        .map_or(DEFAULT, |w| w.clamp(MIN, MAX))
}

/// Best effort: a read-only home only costs the next start its width.
pub fn save(file: &Path, width: f32) {
    if let Ok(text) = serde_json::to_string(&Saved { width }) {
        let tmp = file.with_extension("json.tmp");
        if std::fs::write(&tmp, text).is_ok() {
            let _ = std::fs::rename(&tmp, file);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_clamps() {
        let dir = std::env::temp_dir().join(format!("captain-desktop-side-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = path(&dir);
        assert!((load(&f) - DEFAULT).abs() < f32::EPSILON);
        save(&f, 400.0);
        assert!((load(&f) - 400.0).abs() < f32::EPSILON);
        save(&f, 5000.0);
        assert!((load(&f) - MAX).abs() < f32::EPSILON);
        std::fs::write(&f, "not json").unwrap_or(());
        assert!((load(&f) - DEFAULT).abs() < f32::EPSILON);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
