//! The shelf switch at the top of both library pages: the shelf you are on is filled, the other
//! one is a quiet button, as on a task page's tabs.

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{App, IntoElement};

use super::Shelf;
use crate::app::nav;
use crate::ui::parts;
use crate::ui::tone::Tone;

pub fn shelves(on: Shelf, cx: &App) -> impl IntoElement + use<> {
    h_flex()
        .id("library-shelves")
        .w_full()
        .flex_none()
        .gap_1()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(Tone::Border.hsla(cx))
        .children(Shelf::ALL.map(|s| {
            let b = if s == on {
                parts::primary(s.key(), s.label())
            } else {
                parts::quiet(s.key(), s.label())
            };
            b.on_click(move |_, _, cx| nav::go(s.route(), cx))
        }))
}
