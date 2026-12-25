//! How the page divides between the tree of tasks and the plan (Luke 12/25: half each): the person
//! drags the line between them, and the width is kept in `<captain home>/desktop-plan-tree.json`.
//! Platform-free.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ui::saved;

/// The tree never gets narrower than this.
pub const MIN: f32 = 200.;
/// What the plan's text and the comments' rail keep.
pub const REST: f32 = 500.;
/// The comments' width, and that of the rail that is left when they are shut.
pub const LIST_W: f32 = 340.;
pub const RAIL_W: f32 = 48.;
/// The plan's text beside open comments and the tree has at least this much.
const TEXT: f32 = 400.;

/// The tree's width on a page `room` wide: the person's own, or half.
#[must_use]
pub fn fit(own: Option<f32>, room: f32) -> f32 {
    own.filter(|w| w.is_finite())
        .unwrap_or(room / 2.)
        .clamp(MIN, (room - REST).max(MIN))
}

/// What a tree `width` wide gives the comments that open on a page with no other room; 0 where the
/// text would get too narrow even so, and they go over it.
#[must_use]
pub fn given(width: f32, room: f32) -> f32 {
    let gives = (width - MIN).clamp(0., LIST_W - RAIL_W);
    if room - (width - gives) - LIST_W < TEXT {
        0.
    } else {
        gives
    }
}

/// The person's own width, for every plan, and where it is kept. Tests keep none, so they never
/// write a file.
#[derive(Debug, Default)]
pub struct Split {
    pub own: Option<f32>,
    file: Option<PathBuf>,
}

#[derive(Serialize, Deserialize)]
struct Saved {
    width: f32,
}

impl Split {
    #[must_use]
    pub fn kept_in(captain_home: &Path) -> Self {
        let file = captain_home.join("desktop-plan-tree.json");
        Self {
            own: saved::read::<Saved>(&file).map(|s| s.width),
            file: Some(file),
        }
    }

    /// Best effort: a read-only home only costs the next start its width.
    pub fn save(&self) {
        if let (Some(file), Some(width)) = (&self.file, self.own) {
            saved::write(file, &Saved { width });
        }
    }
}

#[cfg(any(target_os = "macos", captain_desktop_linux))]
impl gpui_kit::Global for Split {}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.5
    }

    #[test]
    fn half_each_until_dragged_and_both_keep_their_room() {
        assert!(near(fit(None, 1200.), 600.));
        assert!(near(fit(Some(300.), 1200.), 300.));
        // Dragged on a larger screen.
        assert!(near(fit(Some(1100.), 1200.), 700.));
        assert!(near(fit(None, 860.), 360.));
        assert!(near(fit(None, 600.), MIN) && near(fit(Some(f32::NAN), 1200.), 600.));
    }

    #[test]
    fn the_tree_makes_room_for_the_comments() {
        // The text keeps its width while the tree has it to give.
        assert!(near(given(590., 1180.), LIST_W - RAIL_W));
        // Down to the least the tree needs.
        assert!(near(given(450., 1000.), 250.));
        // Too little even so.
        assert!(near(given(400., 900.), 0.));
    }

    #[test]
    fn it_comes_back_as_it_was_left() {
        let dir = tempfile::tempdir().unwrap();
        let mut split = Split::kept_in(dir.path());
        assert_eq!(split.own, None);
        split.own = Some(512.);
        split.save();
        assert_eq!(Split::kept_in(dir.path()).own, Some(512.));
    }
}
