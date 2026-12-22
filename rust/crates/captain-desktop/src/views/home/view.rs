//! Home: Captain's panel, and on its right the Needs-you cards (what waits on the person). The
//! task list is the sidebar's alone: Home showed the same tasks again (Luke 12/21, "左边和右边不是
//! 一样的吗"). With nothing waiting the column goes, and Captain gets the width.

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyView, App, Entity, Focusable as _, Subscription, TestSupportExt as _, Window};
use gpui_kit::{div, px};

use crate::app::nav;
use crate::app::routes::Route;
use crate::store::Store;
use crate::tf;
use crate::ui::tone::Tone;
use crate::views::asks::view::Cards;
use crate::views::captain::view::CaptainPanel;

/// The page for `Route::Home`.
pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| Home::new(window, cx)).into()
}

#[allow(missing_debug_implementations)] // holds entities
pub struct Home {
    cards: Entity<Cards>,
    captain: Entity<CaptainPanel>,
    _subs: Vec<Subscription>,
}

impl Home {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store: Entity<Store> = nav::store(cx);
        // Home opens ready for the cards' one-key answers.
        let cards = cx.new(|cx| Cards::new(None, cx));
        window.focus(&cards.read(cx).focus_handle(cx), cx);
        let captain = cx.new(|cx| CaptainPanel::new(window, cx));
        let subs = vec![
            // A card coming or going shows or hides the column.
            cx.observe(&store, |_, _, cx| cx.notify()),
            // "放大" gives Captain the whole page.
            cx.observe(&captain, |_, _, cx| cx.notify()),
            // Coming back to Home gives the cards the keys again.
            cx.observe_in(&nav::navigator(cx), window, |this, nav, window, cx| {
                if *nav.read(cx).current() == Route::Home {
                    window.focus(&this.cards.read(cx).focus_handle(cx), cx);
                }
            }),
        ];
        Self {
            cards,
            captain,
            _subs: subs,
        }
    }
}

/// The right column: wide enough for a Needs-you card's buttons on one line.
const SIDE_W: f32 = 420.;

impl Render for Home {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = self.cards.read(cx).cards(cx).len();
        let wide = self.captain.read(cx).wide;
        let captain = div()
            .h_full()
            .flex_1()
            .min_w_0()
            .child(self.captain.clone());
        let side = v_flex()
            .id("home-needs-you")
            .test_support()
            .aria_label(tf!("等你处理 · {waiting}", "Needs you · {waiting}"))
            .w(px(SIDE_W))
            .flex_none()
            .h_full()
            .p_3()
            .gap_2()
            .border_l_1()
            .border_color(Tone::Border.hsla(cx))
            .overflow_y_scroll()
            .child(
                div()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(tf!("等你处理 · {waiting}", "Needs you · {waiting}")),
            )
            .child(self.cards.clone());
        gpui_kit::component::h_flex()
            .size_full()
            .child(captain)
            .when(!wide && waiting > 0, |h| h.child(side))
    }
}
