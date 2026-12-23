//! The diff's view switch: both views named, the current one filled. One button that named the
//! *other* view read as a label for the current one (Luke 12/22).

use gpui_kit::component::diff::DiffMode;
use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{App, Div};

use super::parts;
use crate::t;

/// `ids`: the split and the unified button's element ids. `current`: none while something else shows.
pub fn switch(
    ids: [&'static str; 2],
    current: Option<DiffMode>,
    cx: &App,
    pick: impl Fn(DiffMode, &mut App) + Clone + 'static,
) -> Div {
    let [split, unified] = ids;
    let options = [
        (split, DiffMode::Split, t!("并排", "Side by side")),
        (unified, DiffMode::Unified, t!("统一", "Unified")),
    ];
    h_flex().gap_1().children(options.map(|(id, mode, label)| {
        let pick = pick.clone();
        parts::choice(id, label, Some(mode) == current, cx).on_click(move |_, _, cx| pick(mode, cx))
    }))
}
