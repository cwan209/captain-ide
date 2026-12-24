//! How wide the file beside Captain's chat is: the person drags its edge, and the width is kept in
//! `<captain home>/desktop-beside.json`. Platform-free.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::ui::saved;

/// The chat never gets narrower than this.
pub const CHAT_MIN: f32 = 320.0;
/// Nor the file: its buttons need one line.
pub const MIN: f32 = 360.0;
/// Room for the chat and a file with the cards open next to them.
const WITH_CARDS: f32 = 1200.0;

/// Whether a page this wide has room for the chat and a file. In a narrower one the file lies over
/// the chat.
#[must_use]
pub fn roomy(page: f32) -> bool {
    page >= CHAT_MIN + MIN
}

/// Whether the cards can stay open in a third column, when the three get this much.
#[must_use]
pub fn roomy_with_cards(rest: f32) -> bool {
    rest >= WITH_CARDS
}

/// The widest a file may be in a page this wide.
#[must_use]
pub fn most(page: f32) -> f32 {
    (page - CHAT_MIN).max(MIN)
}

/// The width to open with: the person's own, or half the page.
#[must_use]
pub fn fit(saved: Option<f32>, page: f32) -> f32 {
    saved
        .filter(|w| w.is_finite())
        .unwrap_or(page / 2.)
        .clamp(MIN, most(page))
}

#[derive(Serialize, Deserialize)]
struct Saved {
    width: f32,
}

#[must_use]
pub fn path(captain_home: &Path) -> PathBuf {
    captain_home.join("desktop-beside.json")
}

/// None when the edge was never dragged, or the file is unreadable.
#[must_use]
pub fn load(file: &Path) -> Option<f32> {
    saved::read::<Saved>(file).map(|s| s.width)
}

/// Best effort: a read-only home only costs the next start its width.
pub fn save(file: &Path, width: f32) {
    saved::write(file, &Saved { width });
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

    fn near(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.5
    }

    #[test]
    fn the_chat_and_the_file_both_keep_their_room() {
        assert!(near(fit(None, 1000.), 500.));
        assert!(near(fit(Some(620.), 1000.), 620.));
        // Dragged on a larger screen.
        assert!(near(fit(Some(1400.), 1000.), 680.));
        assert!(near(fit(Some(f32::NAN), 1000.), 500.));
        assert!(near(fit(None, 100.), MIN));
        assert!(roomy(680.) && !roomy(679.));
    }

    #[test]
    fn it_comes_back_as_it_was_left() {
        let dir = tempfile::tempdir().unwrap();
        let file = path(dir.path());
        assert_eq!(load(&file), None);
        save(&file, 512.);
        assert_eq!(load(&file), Some(512.));
    }
}
