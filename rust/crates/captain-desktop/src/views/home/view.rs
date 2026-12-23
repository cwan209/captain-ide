//! Home: Captain's panel, and on its right the Needs-you cards (what waits on the person). The
//! task list is the sidebar's alone: Home showed the same tasks again (Luke 12/21, "左边和右边不是
//! 一样的吗"). With nothing waiting the column goes, and Captain gets the width. Under both, the
//! person's own terminal ([`super::shell`]).

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyView, App, Entity, Focusable as _, MouseButton, Subscription, TestSupportExt as _, Window,
    div, px, relative,
};

use super::shell::{self, Dock};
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
    shell: Entity<Dock>,
    _subs: Vec<Subscription>,
}

impl Home {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let store: Entity<Store> = nav::store(cx);
        // Home opens ready for the cards' one-key answers.
        let cards = cx.new(|cx| Cards::new(None, cx));
        window.focus(&cards.read(cx).focus_handle(cx), cx);
        let captain = cx.new(|cx| CaptainPanel::new(window, cx));
        let shell = shell::dock(cx);
        let subs = vec![
            // A card coming or going shows or hides the column.
            cx.observe(&store, |_, _, cx| cx.notify()),
            // Not to the cards: the next letters typed must not answer one.
            cx.subscribe_in(&shell, window, |this, _, _: &shell::Closed, window, cx| {
                this.captain.update(cx, |c, cx| c.focus(window, cx));
            }),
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
            shell,
            _subs: subs,
        }
    }
}

/// The right column: wide enough for a Needs-you card's buttons on one line.
const SIDE_W: f32 = 420.;

/// Below this window width the cards go above the chat: beside them it was a strip a few words
/// wide (Mac mini 12/22, 900 px).
const NARROW: f32 = 1080.;

impl Render for Home {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let waiting = self.cards.read(cx).cards(cx).len();
        let narrow = window.viewport_size().width < px(NARROW);
        let captain = div()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .when(!narrow, Styled::h_full)
            .child(self.captain.clone());
        let side = v_flex()
            .id("home-needs-you")
            .test_support()
            .aria_label(tf!("等你处理 · {waiting}", "Needs you · {waiting}"))
            .flex_none()
            .p_3()
            .gap_2()
            .map(|d| {
                if narrow {
                    d.w_full().max_h(relative(0.5)).border_b_1()
                } else {
                    d.w(px(SIDE_W)).h_full().border_l_1()
                }
            })
            .border_color(Tone::Border.hsla(cx))
            .overflow_y_scroll()
            .track_scroll(self.cards.read(cx).scroll())
            .child(
                div()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .child(tf!("等你处理 · {waiting}", "Needs you · {waiting}")),
            )
            .child(self.cards.clone());
        let side = (waiting > 0).then_some(side);
        let above = if narrow {
            v_flex().size_full().children(side).child(captain)
        } else {
            h_flex().size_full().child(captain).children(side)
        };
        v_flex()
            .size_full()
            .on_mouse_move(cx.listener(|this, ev, _, cx| {
                this.shell.update(cx, |s, cx| s.drag_to(ev, cx));
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| this.shell.update(cx, Dock::drop_edge)),
            )
            .child(div().flex_1().min_h_0().w_full().child(above))
            .child(self.shell.clone())
    }
}
