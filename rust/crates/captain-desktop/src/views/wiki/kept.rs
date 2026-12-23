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

const UNDER: &str = "wiki ";

/// By page id.
fn key(id: &str) -> String {
    format!("{UNDER}{id}")
}

impl Kept {
    /// A route names a page by its slug, or by its id when a task or another page links to it:
    /// a draft kept under one name was not found under the other (exploratory test 12/23).
    fn is_of(&self, name: &str) -> bool {
        self.draft.id == name || self.draft.slug == name
    }

    #[must_use]
    pub fn of(name: &str, cx: &App) -> Option<Self> {
        kept::under(UNDER, cx)
            .filter_map(|text| serde_json::from_str::<Self>(text).ok())
            .find(|k| k.is_of(name))
    }

    /// Keeps the draft; one without changes is dropped.
    pub fn keep(self, cx: &mut App) {
        let key = key(&self.draft.id);
        match serde_json::to_string(&self) {
            Ok(text) if self.draft.dirty() => kept::put(&key, text, cx),
            _ => kept::forget(&key, cx),
        }
    }

    pub fn forget(name: &str, cx: &mut App) {
        if let Some(k) = Self::of(name, cx) {
            kept::forget(&key(&k.draft.id), cx);
        }
    }
}
