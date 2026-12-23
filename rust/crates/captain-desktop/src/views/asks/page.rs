//! The 等你处理 page (#604): only the cards, the width of the window, keys on them. Home shows the
//! same cards next to the task table and Captain; this page is for working through them.

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Entity, Focusable as _, Subscription, TestSupportExt as _, Window, div,
};

use super::held;
use super::view::Cards;
use crate::app::nav;
use crate::store::Store;
use crate::tf;
use crate::ui::tone::Tone;

/// The page for `Route::NeedsYou`.
pub fn page(window: &mut Window, cx: &mut App) -> AnyView {
    cx.new(|cx| NeedsYou::new(window, cx)).into()
}

#[allow(missing_debug_implementations)] // holds entities
pub struct NeedsYou {
    store: Entity<Store>,
    cards: Entity<Cards>,
    _subs: Vec<Subscription>,
}

impl NeedsYou {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let cards = cx.new(|cx| Cards::new(None, cx));
        window.focus(&cards.read(cx).focus_handle(cx), cx);
        cards.update(cx, |cards, cx| cards.turn(cx));
        let subs = vec![cx.observe(&store, |_, _, cx| cx.notify())];
        Self {
            store,
            cards,
            _subs: subs,
        }
    }
}

impl Render for NeedsYou {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = held::waiting(self.store.read(cx).data(), cx);
        v_flex()
            .id("needs-you-page")
            .test_support()
            .size_full()
            .p_4()
            .gap_2()
            .overflow_y_scroll()
            .track_scroll(self.cards.read(cx).scroll())
            .child(div().text_sm().text_color(Tone::Muted.hsla(cx)).child(tf!(
                "等你处理 · {waiting} · 按数字键直接选，] 换下一张",
                "Needs you · {waiting} · press a number to choose, ] for the next card"
            )))
            .child(self.cards.clone())
    }
}
