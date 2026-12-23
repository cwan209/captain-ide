//! The strip at the bottom right that says what was just done and takes it back: one press does a
//! thing, and 撤销 stands there for a moment instead of a question before it (Luke 12/22, design).
//!
//! - [`done`]: it has happened (已保存); 撤销 does the opposite.
//! - [`hold`]: it has not happened yet. It goes out when its time is up, when the next thing takes
//!   the strip, or when the app quits; until then 撤销 means it never happened. For what cannot be
//!   taken back once the daemon has it, such as an answer to an agent.
//! - [`say`] and [`failed`]: words without 撤销. They stand above it and never cut its time short.
//!
//! It lives in the app, not on a page: going elsewhere or closing the window loses nothing.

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

/// How long an act waits for 撤销.
pub const HOLD: Duration = Duration::from_secs(3);
/// How long 撤销 stays for something already done, and how long plain words stay.
pub const SHOW: Duration = Duration::from_secs(4);
/// The line that runs out over a held act moves this often. Each step redraws the window, so it is
/// far from every frame.
const STEP: Duration = Duration::from_millis(50);
const RISE: Duration = Duration::from_millis(220);

type Act = Box<dyn FnOnce(&mut App) -> Task<()>>;
type Undo = Box<dyn FnOnce(&mut App)>;

struct Undoable {
    turn: usize,
    text: SharedString,
    undo: Undo,
    /// What is still to be done; nothing for a thing already done.
    act: Option<Act>,
    /// The share of its time that is left.
    left: f32,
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
        let sent = send_held(cx);
        async move {
            if let Some(sent) = sent {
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

/// Says `text` was done, with 撤销 for [`SHOW`]. `undo` does the opposite; when that fails, it is
/// `undo`'s to say so with [`failed`].
pub fn done(text: impl Into<SharedString>, undo: impl FnOnce(&mut App) + 'static, cx: &mut App) {
    show(text.into(), None, Box::new(undo), SHOW, cx);
}

/// Does `act` in [`HOLD`] unless the person takes it back; `undo` then puts the page back as it
/// was. The page shows it as done at once. `act` starts the call and returns the task that waits
/// for its answer: at quit the app waits a moment for it.
pub fn hold(
    text: impl Into<SharedString>,
    act: impl FnOnce(&mut App) -> Task<()> + 'static,
    undo: impl FnOnce(&mut App) + 'static,
    cx: &mut App,
) {
    show(text.into(), Some(Box::new(act)), Box::new(undo), HOLD, cx);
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

/// What went wrong. It stays until the person closes it or the next words come.
pub fn failed(text: impl Into<SharedString>, cx: &mut App) {
    put_words(text.into(), true, cx);
}

/// Something waits for its time to go out.
#[must_use]
pub fn holds(cx: &mut App) -> bool {
    strip(cx)
        .read(cx)
        .undoable
        .as_ref()
        .is_some_and(|u| u.act.is_some())
}

/// Does the held act now, if there is one, and takes 撤销 away.
pub fn send_held(cx: &mut App) -> Option<Task<()>> {
    let was = strip(cx).update(cx, |s, cx| {
        cx.notify();
        s.undoable.take()
    });
    // Outside the update: the act may speak through the strip.
    Some(was?.act?(cx))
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

fn show(text: SharedString, act: Option<Act>, undo: Undo, time: Duration, cx: &mut App) {
    // There is one 撤销: what it stood for until now is settled.
    if let Some(sent) = send_held(cx) {
        sent.detach();
    }
    let strip = strip(cx);
    let drains = act.is_some() && !cx.reduce_motion();
    let turn = strip.update(cx, |s, cx| {
        s.turns += 1;
        s.undoable = Some(Undoable {
            turn: s.turns,
            text,
            undo,
            act,
            left: 1.,
        });
        cx.notify();
        s.turns
    });
    cx.spawn(async move |cx| {
        let current = |s: &Strip| s.undoable.as_ref().is_some_and(|u| u.turn == turn);
        let step = if drains { STEP } else { time };
        let mut gone = Duration::ZERO;
        while gone < time {
            cx.background_executor().timer(step).await;
            gone += step;
            let left = 1. - gone.as_secs_f32() / time.as_secs_f32();
            let here = strip.update(cx, |s, cx| {
                let here = current(s);
                if let Some(u) = s.undoable.as_mut().filter(|_| here) {
                    u.left = left.max(0.);
                    cx.notify();
                }
                here
            });
            if !here {
                return;
            }
        }
        if let Some(sent) = cx.update(send_held) {
            sent.await;
        }
    })
    .detach();
}

impl Strip {
    fn close_words(&mut self, cx: &mut Context<Self>) {
        self.words = None;
        cx.notify();
    }
}

/// One box of the strip, coming in once per `turn`. `left`: the line that runs out.
fn boxed(
    (id, turn): (&'static str, usize),
    text: &SharedString,
    edge: Tone,
    side: AnyElement,
    left: Option<f32>,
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
                .child(div().flex_1().min_w_0().line_clamp(3).child(text.clone()))
                .child(side),
        )
        .children(left.map(|left| div().h(px(3.)).w(relative(left)).bg(Tone::Text.hsla(cx))));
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
            boxed(("strip-words", w.turn), &w.text, edge, side, None, cx)
        });
        let undoable = self.undoable.as_ref().map(|u| {
            let button = parts::secondary("strip-undo", t!("撤销", "Undo"), cx)
                .flex_none()
                .on_click(|_, _, cx| undo(cx));
            let left = u.act.is_some().then_some(u.left);
            boxed(
                ("strip", u.turn),
                &u.text,
                Tone::Border,
                button.into_any_element(),
                left,
                cx,
            )
        });
        v_flex()
            .absolute()
            .right(px(24.))
            .bottom(px(24.))
            .w(rems(360. / 16.))
            .max_w(relative(0.9))
            .gap_2()
            .text_sm()
            .children(words)
            .children(undoable)
    }
}
