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

/// By page id.
#[derive(Default)]
struct Drafts(HashMap<String, Kept>);

impl Global for Drafts {}

impl Kept {
    /// A route names a page by its slug, or by its id when a task or another page links to it:
    /// a draft kept under one name was not found under the other (exploratory test 12/23).
    fn is_of(&self, name: &str) -> bool {
        self.draft.id == name || self.draft.slug == name
    }

    #[must_use]
    pub fn of(name: &str, cx: &mut App) -> Option<Self> {
        let drafts = &cx.default_global::<Drafts>().0;
        drafts.values().find(|k| k.is_of(name)).cloned()
    }

    /// Keeps the draft; one without changes is dropped.
    pub fn keep(self, cx: &mut App) {
        let drafts = &mut cx.default_global::<Drafts>().0;
        if self.draft.dirty() {
            drafts.insert(self.draft.id.clone(), self);
        } else {
            drafts.remove(&self.draft.id);
        }
    }

    pub fn forget(name: &str, cx: &mut App) {
        let drafts = &mut cx.default_global::<Drafts>().0;
        drafts.retain(|_, k| !k.is_of(name));
    }
}
