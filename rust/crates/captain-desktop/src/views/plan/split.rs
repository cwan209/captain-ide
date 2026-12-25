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
/// With this much it is wide enough.
pub const TEXT_W: f32 = 560.;

/// A list of the tasks needs less than the picture; the plan gets the rest.
const LIST: f32 = 340.;

/// The width of the tasks on a page `room` wide: the person's own, or half, and less for a list.
#[must_use]
pub fn fit(own: Option<f32>, list: bool, room: f32) -> f32 {
    let half = room / 2.;
    own.filter(|w| w.is_finite())
        .unwrap_or(if list { half.min(LIST) } else { half })
        .clamp(MIN, (room - REST).max(MIN))
}

/// What a tree `width` wide gives the comments that open on a page with no other room: no more than
/// the text needs to stay as wide as it was, or wide enough. 0 where it would get too narrow even
/// so, and they go over it.
#[must_use]
pub fn given(width: f32, room: f32) -> f32 {
    let text = (room - width - RAIL_W).min(TEXT_W);
    let gives = (text + LIST_W + width - room).clamp(0., (width - MIN).max(0.));
    if room - (width - gives) - LIST_W < TEXT {
        0.
    } else {
        gives
    }
}

/// What the person chose, for every plan, and where it is kept. Tests keep none, so they never
/// write a file.
#[derive(Debug, Default)]
pub struct Split {
    own: Chosen,
    file: Option<PathBuf>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Chosen {
    width: Option<f32>,
    /// The list has a width of its own: what suits one is wrong for the other.
    list_width: Option<f32>,
    /// The tasks are rows and not a picture (Luke 12/25).
    list: bool,
}

impl Split {
    #[must_use]
    pub fn kept_in(captain_home: &Path) -> Self {
        let file = captain_home.join("desktop-plan-tree.json");
        Self {
            own: saved::read(&file).unwrap_or_default(),
            file: Some(file),
        }
    }

    #[must_use]
    pub fn list(&self) -> bool {
        self.own.list
    }

    pub fn show_list(&mut self, list: bool) {
        self.own.list = list;
        self.save();
    }

    /// The width of the tasks as they show now.
    #[must_use]
    pub fn width(&self, room: f32) -> f32 {
        let own = if self.own.list {
            self.own.list_width
        } else {
            self.own.width
        };
        fit(own, self.own.list, room)
    }

    /// Drags the line to `width`; [`Self::save`] once it is let go.
    pub fn drag_to(&mut self, width: f32, room: f32) {
        let width = Some(fit(Some(width), self.own.list, room));
        if self.own.list {
            self.own.list_width = width;
        } else {
            self.own.width = width;
        }
    }

    /// Best effort: a read-only home only costs the next start what was chosen.
    pub fn save(&self) {
        if let Some(file) = &self.file {
            saved::write(file, &self.own);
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
        let at = |own, room| fit(own, false, room);
        assert!(near(at(None, 1200.), 600.));
        assert!(near(at(Some(300.), 1200.), 300.));
        // Dragged on a larger screen.
        assert!(near(at(Some(1100.), 1200.), 700.));
        assert!(near(at(None, 860.), 360.));
        assert!(near(at(None, 600.), MIN) && near(at(Some(f32::NAN), 1200.), 600.));
        assert!(near(fit(None, true, 1200.), LIST) && near(fit(None, true, 760.), 260.));
    }

    #[test]
    fn the_tree_makes_room_for_the_comments() {
        // The text keeps its width while the tree has it to give.
        assert!(near(given(590., 1180.), LIST_W - RAIL_W));
        // A list has little to give, and the text enough.
        assert!(near(given(LIST, 1180.), 60.));
        // Down to the least the tree needs.
        assert!(near(given(450., 1000.), 250.));
        // Too little even so.
        assert!(near(given(400., 900.), 0.));
    }

    #[test]
    fn it_comes_back_as_it_was_left() {
        let dir = tempfile::tempdir().unwrap();
        let mut split = Split::kept_in(dir.path());
        assert!(!split.list() && near(split.width(1200.), 600.));
        split.drag_to(512., 1200.);
        split.show_list(true);
        assert!(near(split.width(1200.), LIST));
        split.drag_to(280., 1200.);
        split.save();
        let mut back = Split::kept_in(dir.path());
        assert!(back.list() && near(back.width(1200.), 280.));
        back.show_list(false);
        assert!(near(back.width(1200.), 512.));
    }

    #[test]
    fn a_file_with_only_a_width_is_read() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("desktop-plan-tree.json"),
            r#"{"width":512}"#,
        )
        .unwrap();
        let split = Split::kept_in(dir.path());
        assert!(!split.list() && near(split.width(1200.), 512.));
    }
}
