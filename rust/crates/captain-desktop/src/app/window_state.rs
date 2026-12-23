//! Where the window was: kept in `<captain home>/desktop-window.json` and reused at the next
//! start, so the app opens where the person left it. Platform-free.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Placement {
    /// From the top left of its display.
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// The display's lasting id; `None` in a file from before 12/23.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display: Option<String>,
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

    /// The same window moved, and if need be shrunk, to lie on the part of a display from
    /// (`left`, `top`) that is `width` by `height`. A place kept from a larger monitor that is gone
    /// now is past the edge of the laptop's own screen, and macOS leaves a window there.
    #[must_use]
    pub fn within(self, (left, top): (f32, f32), (width, height): (f32, f32)) -> Self {
        let w = self.width.min(width);
        let h = self.height.min(height);
        Self {
            x: self.x.min(left + width - w).max(left),
            y: self.y.min(top + height - h).max(top),
            width: w,
            height: h,
            display: self.display,
        }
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
pub fn save(file: &Path, p: &Placement) {
    if let Ok(text) = serde_json::to_string(p) {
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
            display: Some("d1".into()),
        };
        save(&f, &p);
        assert_eq!(load(&f), Some(p.clone()));
        save(&f, &Placement { width: 100.0, ..p });
        assert_eq!(load(&f), None);
        std::fs::write(&f, "not json").unwrap_or(());
        assert_eq!(load(&f), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_place_from_a_larger_monitor_is_moved_onto_the_screen() {
        let at = |x, y, width, height| Placement {
            x,
            y,
            width,
            height,
            display: None,
        };
        let laptop = |p: Placement| p.within((0.0, 33.0), (1512.0, 900.0));
        assert_eq!(
            laptop(at(1800.0, 1000.0, 1200.0, 800.0)),
            at(312.0, 133.0, 1200.0, 800.0)
        );
        assert_eq!(
            laptop(at(-300.0, 0.0, 2400.0, 1300.0)),
            at(0.0, 33.0, 1512.0, 900.0)
        );
        let fits = at(100.0, 80.0, 1200.0, 800.0);
        assert_eq!(laptop(fits.clone()), fits);
    }

    #[test]
    fn a_file_from_before_the_display_was_kept_still_loads() {
        let old = r#"{"x":80.0,"y":57.0,"width":1440.0,"height":900.0}"#;
        let p: Placement = serde_json::from_str(old).unwrap();
        assert_eq!((p.x, p.display), (80.0, None));
    }
}
