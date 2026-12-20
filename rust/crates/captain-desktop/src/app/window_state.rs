//! Where the window was: kept in `<captain home>/desktop-window.json` and reused at the next
//! start, so the app opens where the person left it. Platform-free.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Placement {
    pub const MIN_WIDTH: f32 = 720.0;
    pub const MIN_HEIGHT: f32 = 480.0;

    /// A saved size too small to use (or garbage) is not reused.
    #[must_use]
    pub fn usable(self) -> Option<Self> {
        let finite = [self.x, self.y, self.width, self.height]
            .iter()
            .all(|v| v.is_finite());
        (finite && self.width >= Self::MIN_WIDTH && self.height >= Self::MIN_HEIGHT).then_some(self)
    }
}

#[must_use]
pub fn path(captain_home: &Path) -> PathBuf {
    captain_home.join("desktop-window.json")
}

#[must_use]
pub fn load(file: &Path) -> Option<Placement> {
    let text = std::fs::read_to_string(file).ok()?;
    serde_json::from_str::<Placement>(&text).ok()?.usable()
}

/// Best effort: a read-only home only costs the next start its placement.
pub fn save(file: &Path, p: Placement) {
    if let Ok(text) = serde_json::to_string(&p) {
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
    fn round_trips_and_drops_unusable_sizes() {
        let dir = std::env::temp_dir().join(format!("captain-desktop-ws-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let f = path(&dir);
        let p = Placement {
            x: 10.0,
            y: 20.0,
            width: 1300.0,
            height: 800.0,
        };
        save(&f, p);
        assert_eq!(load(&f), Some(p));
        save(&f, Placement { width: 100.0, ..p });
        assert_eq!(load(&f), None);
        std::fs::write(&f, "not json").unwrap_or(());
        assert_eq!(load(&f), None);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
