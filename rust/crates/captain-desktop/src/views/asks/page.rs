//! The 等你处理 page (#604): only the cards, the width of the window, keys on them. Home shows the
//! same cards next to the task table and Captain; this page is for working through them.

use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Entity, Focusable as _, Subscription, TestSupportExt as _, Window, div,
};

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
        let waiting = self.store.read(cx).data().asks().count();
        v_flex()
            .id("needs-you-page")
            .test_support()
            .size_full()
            .p_4()
            .gap_2()
            .overflow_y_scroll()
            .track_scroll(self.cards.read(cx).scroll())
            .child(div().text_sm().text_color(Tone::Muted.hsla(cx)).child(tf!(
                "等你处理 · {waiting} · ] 换下一张，连按两次按钮的字母回答（鼠标停在按钮上能看到）",
                "Needs you · {waiting} · ] next card; press a button's letter twice to answer (hover to see it)"
            )))
            .child(self.cards.clone())
    }
}
