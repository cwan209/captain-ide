//! The tray: every card that waits on the person, at the right edge of the window on any page. The
//! title bar's 等你处理 opens and closes it, so answering never means leaving what is on screen.

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Entity, FocusHandle, Focusable, FontWeight, KeyDownEvent, Subscription,
    TestSupportExt as _, Window, div, px, rems,
};

use super::card::Kind;
use super::held;
use super::review_line::ReviewLine;
use super::view::Cards;
use crate::app::nav;
use crate::store::Store;
use crate::ui::motion;
use crate::ui::parts;
use crate::ui::tone::Tone;
use crate::{t, tf};

/// Wide enough for a card's buttons on one line. It grows with the text size.
pub const WIDTH: f32 = 384.;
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
    review: Entity<ReviewLine>,
    /// Counts the times it opened: it comes in each time.
    opened: usize,
    /// Something else stands at the right of the page: it lies over that (the frame says so).
    pub over: bool,
    _subs: Vec<Subscription>,
}

impl Tray {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let store = nav::store(cx);
        let cards = cx.new(|cx| Cards::new(None, cx));
        let review = cx.new(ReviewLine::new);
        let subs = vec![
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.observe(&cards, |_, _, cx| cx.notify()),
            cx.observe(&review, |_, _, cx| cx.notify()),
        ];
        Self {
            store,
            cards,
            review,
            opened: 0,
            over: false,
            _subs: subs,
        }
    }

    /// There is something to show: a card, or words whose card is gone.
    #[must_use]
    pub fn shows(&self, cx: &App) -> bool {
        self.cards.read(cx).shows(cx)
    }

    /// How many finished PRs wait to be read and merged. They are no cards.
    pub fn to_review(&self, cx: &mut App) -> usize {
        self.review.update(cx, ReviewLine::follow);
        self.review.read(cx).waiting(cx)
    }

    /// The asks of the cards an agent stands still for until the person allows something.
    #[must_use]
    pub fn permissions(&self, cx: &App) -> Vec<String> {
        let mut cards = self.cards.read(cx).cards(cx);
        cards.retain(|c| {
            matches!(
                c.kind,
                Kind::Permission | Kind::TerminalPermission | Kind::TerminalQuestion
            )
        });
        cards.into_iter().map(|c| c.ask_id).collect()
    }

    /// The card of ask `id` is the open one. Nobody turned to it: the number keys stay off.
    pub fn point_at(&self, id: String, cx: &mut Context<Self>) {
        self.cards.update(cx, |cards, cx| cards.point_at(id, cx));
    }

    /// It was put on the screen. By itself, it leaves the keyboard where it is.
    pub fn open(&mut self, cx: &mut Context<Self>) {
        self.opened += 1;
        self.cards.update(cx, |cards, _| cards.keep_in_view());
        cx.notify();
    }

    /// The person asked for it: the number keys are its own now.
    pub fn turn(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.cards.update(cx, |cards, cx| cards.turn(cx));
        window.focus(&self.focus_handle(cx), cx);
        cx.notify();
    }

    /// The language changed. The tray is not built again as pages are: it knows what the person
    /// opened, and holds words whose card is gone.
    pub fn say_again(&self, window: &mut Window, cx: &mut App) {
        self.cards
            .update(cx, |cards, cx| cards.say_again(window, cx));
    }

    /// A key nothing on the page wanted.
    pub fn key(&self, ev: &KeyDownEvent, window: &mut Window, cx: &mut App) {
        self.cards
            .update(cx, |cards, cx| cards.key_down(ev, window, cx));
    }
}

impl Focusable for Tray {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        self.cards.read(cx).focus_handle(cx)
    }
}

impl Render for Tray {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.review.update(cx, ReviewLine::follow);
        let waiting = held::waiting(self.store.read(cx).data(), cx);
        let label = tf!("等你处理 · {waiting}", "Needs you · {waiting}");
        let over = self.over || window.viewport_size().width < px(NARROW);
        // Said only while it is true: a number typed in a box or a terminal is not an answer.
        let cards = self.cards.read(cx);
        let all = cards.cards(cx);
        let keys = cards.live(&all, cards.open_at(&all), window, cx);
        let head = h_flex()
            .flex_none()
            .h(rems(52. / 16.))
            .pl_4()
            .pr_3()
            .gap_3()
            .child(
                div()
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(t!("等你处理", "Needs you")),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .text_sm()
                    .text_color(Tone::Muted.hsla(cx))
                    .when(keys, |d| {
                        d.child(t!("按数字键直接选", "Press a number to choose"))
                    }),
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
            // The strip lies over the bottom: the last card scrolls clear of it.
            .pb(px(88.))
            .overflow_y_scroll()
            .track_scroll(self.cards.read(cx).scroll())
            .child(self.cards.clone())
            .child(self.review.clone());
        let inside = v_flex().relative().size_full().child(head).child(cards);
        div()
            .id("tray")
            .test_support()
            .aria_label(label)
            .flex_none()
            .w(rems(WIDTH / 16.))
            .max_w_full()
            .h_full()
            .bg(Tone::Background.hsla(cx))
            .border_l_1()
            .border_color(Tone::Border.hsla(cx))
            .when(over, |d| {
                d.absolute().top_0().right_0().occlude().shadow_lg()
            })
            .child(motion::fade_in("tray-in", self.opened, inside))
    }
}
