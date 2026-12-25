//! How wide the task page's right column (its code, or detail + links) is: the person drags its edge, and the
//! width is kept in `<captain home>/desktop-task-side.json` for every task page and the next start
//! (Luke 12/21: 280 px made a long brief a long scroll). Platform-free.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ui::saved;

pub const DEFAULT: f32 = 560.0;
pub const MIN: f32 = 220.0;
pub const MAX: f32 = 1600.0;
/// The terminal beside it never gets narrower than this.
pub const TERMINAL_MIN: f32 = 240.0;
/// What the sidebar takes of the window.
const SIDEBAR: f32 = 260.0;
/// A page narrower than this has no room for a terminal and a diff side by side.
const ROOMY: f32 = 700.0;

/// Whether the page in a window this wide has room for the terminal and the code beside it.
#[must_use]
pub fn roomy(window: f32) -> bool {
    window - SIDEBAR >= ROOMY
}

/// The width to open with in a window this wide: a saved one may come from a larger screen, and
/// must leave the terminal about half of this one.
#[must_use]
pub fn fit(saved: f32, window: f32) -> f32 {
    let share = if roomy(window) { 0.55 } else { 0.4 };
    saved.min((window - SIDEBAR) * share).max(MIN)
}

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
    saved::read::<Saved>(file)
        .map(|s| s.width)
        .filter(|w| w.is_finite())
        .map_or(DEFAULT, |w| w.clamp(MIN, MAX))
}

/// Best effort: a read-only home only costs the next start its width.
pub fn save(file: &Path, width: f32) {
    saved::write(file, &Saved { width });
}

/// Where the running app keeps it. Tests install none, so they never read or write a file.
#[cfg(any(target_os = "macos", captain_desktop_linux))]
#[derive(Debug)]
pub struct File(pub PathBuf);

#[cfg(any(target_os = "macos", captain_desktop_linux))]
impl gpui_kit::Global for File {}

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

    #[test]
    fn leaves_the_terminal_its_room() {
        assert!((fit(640.0, 1728.0) - 640.0).abs() < 1.0);
        assert!((fit(640.0, 1280.0) - 561.0).abs() < 1.0);
        assert!((fit(640.0, 820.0) - 224.0).abs() < 1.0);
        assert!((fit(640.0, 500.0) - MIN).abs() < 1.0);
        assert!(roomy(1280.0) && !roomy(820.0));
    }
}
