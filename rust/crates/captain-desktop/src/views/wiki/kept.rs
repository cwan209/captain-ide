//! Unsaved wiki drafts, kept while their page is built again.

use std::collections::HashMap;

use gpui_kit::{App, Global};

use super::edit::Draft;

/// An unsaved draft that outlives its page: switching the language builds every page again
/// (exploratory test 12/22). Unlike `ui::kept` it keeps the version the draft started from, so a
/// save still does not replace someone else's edit unseen. In memory only.
#[derive(Debug, Clone)]
pub struct Kept {
    pub draft: Draft,
    /// The person was told that someone else saved meanwhile.
    pub crossed: bool,
}

#[derive(Default)]
struct Drafts(HashMap<String, Kept>);

impl Global for Drafts {}

impl Kept {
    #[must_use]
    pub fn of(slug: &str, cx: &mut App) -> Option<Self> {
        cx.default_global::<Drafts>().0.get(slug).cloned()
    }

    /// Keeps the draft of the page opened as `slug`; one without changes is dropped.
    pub fn keep(self, slug: &str, cx: &mut App) {
        if self.draft.dirty() {
            cx.default_global::<Drafts>().0.insert(slug.into(), self);
        } else {
            Self::forget(slug, cx);
        }
    }

    pub fn forget(slug: &str, cx: &mut App) {
        cx.default_global::<Drafts>().0.remove(slug);
    }
}
