//! Unsaved wiki drafts, kept while their page is built again and until the app is next started.

use gpui_kit::App;
use serde::{Deserialize, Serialize};

use super::edit::Draft;
use crate::ui::kept;

/// An unsaved draft that outlives its page: switching the language builds every page again
/// (exploratory test 12/22). Unlike a plain box it keeps the version the draft started from, so a
/// save still does not replace someone else's edit unseen.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Kept {
    pub draft: Draft,
    /// The person was told that someone else saved meanwhile.
    pub crossed: bool,
}

fn key(slug: &str) -> String {
    format!("wiki {slug}")
}

impl Kept {
    #[must_use]
    pub fn of(slug: &str, cx: &mut App) -> Option<Self> {
        serde_json::from_str(&kept::get::<String>(&key(slug), cx)?).ok()
    }

    /// Keeps the draft of the page opened as `slug`; one without changes is dropped.
    pub fn keep(self, slug: &str, cx: &mut App) {
        match serde_json::to_string(&self) {
            Ok(text) if self.draft.dirty() => kept::put(&key(slug), text, cx),
            _ => Self::forget(slug, cx),
        }
    }

    /// The page opened as `slug` has an unsaved draft.
    #[must_use]
    pub fn has(slug: &str, cx: &App) -> bool {
        kept::has(&key(slug), cx)
    }

    pub fn forget(slug: &str, cx: &mut App) {
        kept::forget(&key(slug), cx);
    }
}
