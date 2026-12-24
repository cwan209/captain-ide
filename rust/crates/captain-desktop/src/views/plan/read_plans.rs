//! The plans as the person last read them, kept in Captain's home too. In memory only, a restart
//! forgot them: a plan that had just been rewritten said that nothing had changed, without one mark,
//! and could be approved unread (a try with a real leader, 12/24).

use gpui_kit::{App, Global};
use serde::{Deserialize, Serialize};

use super::changed::Read;
use crate::ui::{draft, saved};

const FILE: &str = "desktop-plans-read.json";

/// A plan that was approved is not asked for again: past this many, those read longest ago go.
const MOST: usize = 12;

/// By top-level task, last read last. They belong to the app: the page is made anew each time the
/// person comes back to it, and what changed while they were away is news too.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(super) struct ReadPlans(Vec<(String, Read)>);

impl Global for ReadPlans {}

impl ReadPlans {
    fn of(cx: &mut App) -> &mut Self {
        if !cx.has_global::<Self>() {
            let file = draft::in_home(FILE, cx);
            let known = file.and_then(|f| saved::read::<Self>(&f));
            cx.set_global(known.unwrap_or_default());
        }
        cx.global_mut::<Self>()
    }

    fn put(&mut self, root: &str, read: Read) {
        self.0.retain(|(r, _)| r != root);
        self.0.push((root.to_owned(), read));
        let over = self.0.len().saturating_sub(MOST);
        self.0.drain(..over);
    }

    pub(super) fn get(root: &str, cx: &mut App) -> Option<Read> {
        let all = &Self::of(cx).0;
        all.iter().find(|(r, _)| r == root).map(|(_, r)| r.clone())
    }

    /// Here and, when the plan is another than the one kept, in the file. Only `root` changes there:
    /// a second app open on this home may have written others since.
    pub(super) fn keep(root: &str, read: Read, cx: &mut App) {
        let same = Self::get(root, cx).is_some_and(|r| r.same_plan(&read));
        if !same && let Some(file) = draft::in_home(FILE, cx) {
            let mut all = saved::read::<Self>(&file).unwrap_or_default();
            all.put(root, read.clone());
            saved::write(&file, &all);
        }
        Self::of(cx).put(root, read);
    }

    pub(super) fn change(root: &str, cx: &mut App, f: impl FnOnce(&mut Read)) {
        if let Some((_, r)) = Self::of(cx).0.iter_mut().find(|(r, _)| r == root) {
            f(r);
        }
    }
}
