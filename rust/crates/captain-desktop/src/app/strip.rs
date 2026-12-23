//! The strip at the bottom right that says what was just done.
//!
//! - [`done`]: it has happened (已保存); 撤销 stands there for a moment and does the opposite.
//! - [`say`] and [`failed`]: words without 撤销, above it.
//!
//! Nothing waits here before it happens: an answer goes out at once (Luke 12/23, who had it wait
//! 3 seconds for 撤销 before).
//!
//! It lives in the app, not on a page: going elsewhere loses nothing. So do the calls in [`send`].

use std::time::Duration;

use gpui_kit::component::{Sizable as _, h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, ElementId, Entity, Global, SharedString,
    Subscription, Task, TestSupportExt as _, Window, div, px, relative, rems,
};

use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;

/// How long 撤销 stays for something already done, and how long plain words stay.
pub const SHOW: Duration = Duration::from_secs(4);
/// How long a failure stays, counted while the person has the app in front.
const FAILED: Duration = Duration::from_secs(30);
/// Above Captain's box and its image button, which a failure covered (real Claude, 12/23).
const BOTTOM: f32 = 92. / 16.;
const RISE: Duration = Duration::from_millis(220);

type Undo = Box<dyn FnOnce(&mut App)>;

struct Undoable {
    turn: usize,
    text: SharedString,
    undo: Undo,
}

struct Words {
    turn: usize,
    text: SharedString,
    failed: bool,
}

#[derive(Default)]
#[allow(missing_debug_implementations)] // holds closures
pub struct Strip {
    undoable: Option<Undoable>,
    words: Option<Words>,
    /// Counts what was shown, so an old timer leaves what came after it alone.
    turns: usize,
    /// Calls on their way to the daemon.
    sending: Vec<Task<()>>,
    _quit: Option<Subscription>,
}

struct Held(Entity<Strip>);

impl Global for Held {}

/// The app's strip, made on first use. The frame draws it.
pub fn strip(cx: &mut App) -> Entity<Strip> {
    if let Some(held) = cx.try_global::<Held>() {
        return held.0.clone();
    }
    let quit = cx.on_app_quit(|cx| {
        let sending = strip(cx).update(cx, |s, _| std::mem::take(&mut s.sending));
        async move {
            for sent in sending {
                sent.await;
            }
        }
    });
    let strip = cx.new(|_| Strip {
        _quit: Some(quit),
        ..Strip::default()
    });
    cx.set_global(Held(strip.clone()));
    strip
}

/// Keeps `task`, a call the person made, until it is over: the page may close meanwhile, and at quit
/// the app waits a moment for it.
pub fn send(task: Task<()>, cx: &mut App) {
    strip(cx).update(cx, |s, _| {
        s.sending.retain(|t| !t.is_ready());
        s.sending.push(task);
    });
}

/// Says `text` was done, with 撤销 for [`SHOW`]. `undo` does the opposite; when that fails, it is
/// `undo`'s to say so with [`failed`].
pub fn done(text: impl Into<SharedString>, undo: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    let strip = strip(cx);
    let turn = strip.update(cx, |s, cx| {
        s.turns += 1;
        s.undoable = Some(Undoable {
            turn: s.turns,
            text: text.into(),
            undo: Box::new(undo),
        });
        cx.notify();
        s.turns
    });
    cx.spawn(async move |cx| {
        cx.background_executor().timer(SHOW).await;
        strip.update(cx, |s, cx| {
            if s.undoable.as_ref().is_some_and(|u| u.turn == turn) {
                s.undoable = None;
                cx.notify();
            }
        });
    })
    .detach();
}

/// Plain words that go by themselves.
pub fn say(text: impl Into<SharedString>, cx: &mut App) {
    let turn = put_words(text.into(), false, cx);
    let strip = strip(cx);
    cx.spawn(async move |cx| {
        cx.background_executor().timer(SHOW).await;
        strip.update(cx, |s, cx| {
            if s.words.as_ref().is_some_and(|w| w.turn == turn) {
                s.words = None;
                cx.notify();
            }
        });
    })
    .detach();
}

/// What went wrong. It stays until the person closes it, the next words come, or it stood there for
/// [`FAILED`].
pub fn failed(text: impl Into<SharedString>, cx: &mut App) {
    failed_until(text, cx);
}

/// [`failed`], with what [`over`] takes once it has worked after all.
pub fn failed_until(text: impl Into<SharedString>, cx: &mut App) -> usize {
    let turn = put_words(text.into(), true, cx);
    cx.spawn(async move |cx| {
        let tick = Duration::from_secs(1);
        let mut seen = Duration::ZERO;
        while seen < FAILED {
            cx.background_executor().timer(tick).await;
            let (shown, front) = cx.update(|cx| {
                let shown = strip(cx).read(cx).words.as_ref().map(|w| w.turn);
                (shown == Some(turn), cx.active_window().is_some())
            });
            if !shown {
                return;
            }
            if front {
                seen += tick;
            }
        }
        cx.update(|cx| over(turn, cx));
    })
    .detach();
    turn
}

/// The failure `turn` is over: its words go, if they are still the ones shown.
pub fn over(turn: usize, cx: &mut App) {
    strip(cx).update(cx, |s, cx| {
        if s.words.as_ref().is_some_and(|w| w.turn == turn) {
            s.close_words(cx);
        }
    });
}

/// Takes back what the strip shows.
pub fn undo(cx: &mut App) {
    let was = strip(cx).update(cx, |s, cx| {
        cx.notify();
        s.undoable.take()
    });
    if let Some(was) = was {
        (was.undo)(cx);
    }
}

fn put_words(text: SharedString, failed: bool, cx: &mut App) -> usize {
    strip(cx).update(cx, |s, cx| {
        s.turns += 1;
        let turn = s.turns;
        s.words = Some(Words { turn, text, failed });
        cx.notify();
        turn
    })
}

impl Strip {
    fn close_words(&mut self, cx: &mut Context<Self>) {
        self.words = None;
        cx.notify();
    }
}

/// One box of the strip, coming in once per `turn`.
fn boxed(
    (id, turn): (&'static str, usize),
    text: &SharedString,
    edge: Tone,
    side: AnyElement,
    cx: &App,
) -> impl IntoElement + use<> {
    let what = v_flex()
        .id(id)
        .test_support()
        .aria_label(text.clone())
        .w_full()
        // What is under it does not get its clicks.
        .occlude()
        .overflow_hidden()
        .rounded_lg()
        .border_1()
        .border_color(edge.hsla(cx))
        .bg(Tone::Surface.hsla(cx))
        .shadow_lg()
        .child(
            h_flex()
                .gap_3()
                .min_h(px(48.))
                .pl_4()
                .pr_3()
                .py_2()
                .child(
                    // All of it: cut off, a failure did not say what to do about it.
                    div()
                        .id("strip-text")
                        .flex_1()
                        .min_w_0()
                        .max_h(rems(12.))
                        .overflow_y_scroll()
                        .child(text.clone()),
                )
                .child(side),
        );
    div().w_full().child(what).with_animation(
        ElementId::from(("strip-in", turn)),
        Animation::new(RISE),
        |what, t| what.opacity(t).pt(px(8. * (1. - t))),
    )
}

impl Render for Strip {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let words = self.words.as_ref().map(|w| {
            let close = w.failed.then(|| {
                parts::secondary("strip-close", "✕", cx)
                    .xsmall()
                    .flex_none()
                    .tooltip(t!("关掉这条提示", "Dismiss"))
                    .on_click(cx.listener(|s, _, _, cx| s.close_words(cx)))
            });
            let edge = if w.failed {
                Tone::NeedsYou
            } else {
                Tone::Border
            };
            let side = div().children(close).into_any_element();
            boxed(("strip-words", w.turn), &w.text, edge, side, cx)
        });
        let undoable = self.undoable.as_ref().map(|u| {
            let button = parts::secondary("strip-undo", t!("撤销", "Undo"), cx)
                .flex_none()
                .on_click(|_, _, cx| undo(cx));
            boxed(
                ("strip", u.turn),
                &u.text,
                Tone::Border,
                button.into_any_element(),
                cx,
            )
        });
        v_flex()
            .absolute()
            .right(px(24.))
            .bottom(rems(BOTTOM))
            .w(rems(360. / 16.))
            .max_w(relative(0.9))
            .gap_2()
            .text_sm()
            .children(words)
            .children(undoable)
    }
}
