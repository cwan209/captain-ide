//! The tray: every card that waits on the person, at the right edge of the window on any page. The
//! title bar's 等你处理 opens and closes it, so answering never means leaving what is on screen.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, FocusHandle, Focusable, FontWeight, Subscription, TestSupportExt as _, Window,
    div, px,
};

use super::view::Cards;
use crate::app::nav;
use crate::store::Store;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Wide enough for a card's buttons on one line.
const WIDTH: f32 = 384.;
/// In a narrower window it lies over the page: beside it, the page was a strip a few words wide
/// (Mac mini 12/22, 900 px).
pub const NARROW: f32 = 1100.;

/// The person pressed ✕.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Closed;

impl gpui_kit::EventEmitter<Closed> for Tray {}

#[allow(missing_debug_implementations)] // holds entities
pub struct Tray {
    store: Entity<Store>,
    cards: Entity<Cards>,
    _subs: Vec<Subscription>,
}

impl Tray {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let cards = cx.new(|cx| Cards::new(None, cx));
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&cards, |_, _, cx| cx.notify()),
        ];
        Self {
            store,
            cards,
            _subs: subs,
        }
    }

    /// There is something to show.
    #[must_use]
    pub fn shows(&self, cx: &App) -> bool {
        !self.cards.read(cx).cards(cx).is_empty()
    }

    /// It was put on the screen; the keys are its cards' now.
    pub fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }
}

impl Focusable for Tray {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.cards.read(cx).focus_handle(cx)
    }
}

impl Render for Tray {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = self.store.read(cx).data().asks().count();
        let label = tf!("等你处理 · {waiting}", "Needs you · {waiting}");
        let over = window.viewport_size().width < px(NARROW);
        let head = h_flex()
            .flex_none()
            .h(px(52.))
            .pl_4()
            .pr_3()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("等你处理", "Needs you")),
            )
            .child(
                parts::quiet("tray-close", "✕")
                    .tooltip(t!("收起", "Close"))
                    .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))),
            );
        let cards = div()
            .id("tray-cards")
            .test_support()
            .flex_1()
            .min_h_0()
            .px_3()
            // The strip with 撤销 lies over the bottom: the last card scrolls clear of it.
            .pb(px(88.))
            .overflow_y_scroll()
            .track_scroll(self.cards.read(cx).scroll())
            .child(self.cards.clone());
        let inside = v_flex().relative().size_full().child(head).child(cards);
        div()
            .id("tray")
            .test_support()
            .aria_label(label)
            .flex_none()
            .w(px(WIDTH))
            .max_w_full()
            .h_full()
            .bg(Tone::Background.hsla(cx))
            .border_l_1()
            .border_color(Tone::Border.hsla(cx))
            .when(over, |d| {
                d.absolute().top_0().right_0().occlude().shadow_lg()
            })
            .child(inside)
    }
}
