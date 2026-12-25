//! How much room the file list takes from the open file: the person drags the line between them, and
//! the size is kept in `<captain home>/desktop-code-split.json`, one for all tasks and for both the
//! changes and the whole repository (Luke 12/25: "这块的大小没法儿调整"). Platform-free.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ui::saved;

/// Two or three rows of the list stay in sight.
pub const LIST_MIN_H: f32 = 56.0;
/// The switch over the diff and a few of its lines.
const FILE_MIN_H: f32 = 120.0;
pub const LIST_MIN_W: f32 = 140.0;
const FILE_MIN_W: f32 = 240.0;
/// The most of a page the list takes at the left: the window may be smaller than when it was dragged.
pub const MOST_W: f32 = 0.7;

/// What the person dragged it to; none of either means the default.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
pub struct Size {
    /// Over the diff: its share of the height, so a taller window gives both more.
    #[serde(default)]
    pub over: Option<f32>,
    /// At the left of it: its width.
    #[serde(default)]
    pub left: Option<f32>,
}

impl Size {
    /// The line was dragged to `at`, in a page `whole` long that way.
    pub fn drag(&mut self, stacked: bool, at: f32, whole: f32) {
        if whole <= 0. {
            return;
        }
        if stacked {
            let most = (whole - FILE_MIN_H).max(LIST_MIN_H);
            self.over = Some((at.clamp(LIST_MIN_H, most) / whole).min(1.));
        } else {
            let most = (whole - FILE_MIN_W).max(LIST_MIN_W);
            self.left = Some(at.clamp(LIST_MIN_W, most));
        }
    }

    pub fn reset(&mut self, stacked: bool) {
        if stacked {
            self.over = None;
        } else {
            self.left = None;
        }
    }
}

#[must_use]
pub fn path(captain_home: &Path) -> PathBuf {
    captain_home.join("desktop-code-split.json")
}

/// A size that cannot be drawn counts as none.
#[must_use]
pub fn load(file: &Path) -> Size {
    let s = saved::read::<Size>(file).unwrap_or_default();
    Size {
        over: s.over.filter(|v| (0.0..=1.0).contains(v)),
        left: s.left.filter(|v| v.is_finite() && *v >= LIST_MIN_W),
    }
}

/// Best effort: a read-only home only costs the next start the size.
pub fn save(file: &Path, size: &Size) {
    saved::write(file, size);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: Option<f32>, b: f32) -> bool {
        a.is_some_and(|a| (a - b).abs() < 0.001)
    }

    #[test]
    fn both_sides_of_the_line_keep_their_room() {
        let mut s = Size::default();
        s.drag(true, 300., 600.);
        assert!(near(s.over, 0.5) && s.left.is_none());
        s.drag(true, 590., 600.);
        assert!(near(s.over, 0.8));
        s.drag(true, -20., 560.);
        assert!(near(s.over, 0.1));
        s.drag(false, 900., 1000.);
        assert!(near(s.left, 760.));
        s.drag(false, 10., 1000.);
        assert!(near(s.left, LIST_MIN_W));
        // Too small for both, or not laid out yet.
        s.drag(true, 40., 50.);
        assert!(near(s.over, 1.));
        s.drag(true, 10., 0.);
        assert!(near(s.over, 1.));
        s.reset(true);
        assert!(s.over.is_none() && s.left.is_some());
    }

    #[test]
    fn it_comes_back_as_it_was_left() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        assert_eq!(load(&file), Size::default());
        let size = Size {
            over: Some(0.5),
            left: None,
        };
        save(&file, &size);
        assert_eq!(load(&file), size);
        std::fs::write(&file, r#"{"over": 7, "left": 3}"#).unwrap();
        assert_eq!(load(&file), Size::default());
    }
}
