//! Things that keep moving: the running mark, the sweep over 在想…. Take them from here.
//!
//! **Rule: what moves without end must not redraw.** GPUI's own `with_animation(…repeat())`,
//! `Spinner` and `ShimmerText` ask for a new frame by notifying the view they stand in, and a
//! notified view redraws the whole window: our views are not cached, so one 12 px spinner in the
//! sidebar laid out every message of Captain's chat 60 times a second for as long as a task ran
//! (12/22: up to 33 % of a core on an untouched window).
//!
//! What to do instead:
//! - **Endless motion** (spin, pulse, blink, sweep): an SVG with `with_timed_transformation`. It is
//!   painted once; GPUI then only moves it in the picture it already has. It can turn, slide,
//!   scale and fade a single-colour SVG, nothing else: text and boxes cannot move this way, so lay
//!   an SVG over them ([`thinking_text`]) or beside them ([`spinner`]). Cap it at [`FPS`].
//! - **A short one-off** (a card opens, a bar grows to its new length): [`glide`], [`fill`],
//!   [`fold`], [`fade_in`] and [`once`] below. Each redraws the window while it runs, so keep it
//!   well under a second and never start it again by itself, from a timer or from every store
//!   change. With 减弱动态效果 on they all go straight to the end.
//! - **A clock or counter**: `cx.notify()` once a second, only while it is on screen.
//!
//! `motion_scan.rs` finds the endless kinds in the source; `tests/redraws_ui.rs` counts redraws on
//! every page. A new page or a new moving part goes in there.

use std::hash::{DefaultHasher, Hash, Hasher as _};
use std::time::Duration;

use gpui_kit::base::{
    Easing as Curve, Keyframe, Keyframes, MotionReveal, Spring, Timing, Transition,
    animate_keyframes, spring, transition,
};
use gpui_kit::component::{IconName, IconNamed as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    Animation, AnimationExt as _, AnyElement, App, Easing, ElementId, Hsla, Pixels, SharedString,
    SpringTarget, TimedTransformation, Transformation, Window, div, point, px, svg,
};

/// Smooth enough for small marks, and half the frames of a 60 Hz screen (a quarter of a 120 Hz one).
pub(super) const FPS: f32 = 30.;

/// Something is being worked on: a turning wheel, `size` wide.
#[must_use]
pub fn spinner(size: Pixels, color: Hsla) -> AnyElement {
    svg()
        .flex_none()
        .size(size)
        .path(IconName::Loader.path())
        .text_color(color)
        .with_timed_transformation(
            TimedTransformation::rotation(Duration::from_millis(800), Transformation::default())
                .with_easing(Easing::EaseInOut)
                .with_max_fps(FPS),
        )
        .into_any_element()
}

/// A soft band in the middle of a wide empty strip. One size for every text, because GPUI keeps
/// each size it ever drew.
const BAND: &[u8] = br##"<svg xmlns="http://www.w3.org/2000/svg" width="240" height="24" viewBox="0 0 240 24"><defs><linearGradient id="g"><stop offset="0" stop-color="#000" stop-opacity="0"/><stop offset=".5" stop-color="#000" stop-opacity=".7"/><stop offset="1" stop-color="#000" stop-opacity="0"/></linearGradient></defs><rect x="80" width="80" height="24" fill="url(#g)"/></svg>"##;

/// One line of text (up to about 200 px) that a band in `background`, the colour it stands on,
/// passes over from left to right.
#[must_use]
pub fn thinking_text(text: SharedString, background: Hsla) -> AnyElement {
    let sweep = |x| Transformation::translate(point(px(x), px(0.)));
    div()
        .relative()
        .min_w_0()
        .overflow_hidden()
        .child(text)
        .child(
            svg()
                .absolute()
                .top_0()
                .left_0()
                .w(px(240.))
                .h(px(24.))
                .data(BAND)
                .text_color(background)
                .with_timed_transformation(
                    TimedTransformation::new(Duration::from_millis(1600))
                        .from(sweep(-160.))
                        .to(sweep(160.))
                        .with_max_fps(FPS),
                ),
        )
        .into_any_element()
}

/// Things that move: a node, the camera, the pill under the chosen row. Passes its target by a
/// hair, so it reads as arriving.
const GLIDE: Spring = Spring::new(Duration::from_millis(430))
    .with_damping(0.86)
    .with_epsilon(0.1);
/// Things with an edge they must not pass: a bar in its track.
const FILL: Spring = Spring::new(Duration::from_millis(600)).with_epsilon(0.002);
const FOLD: Duration = Duration::from_millis(280);
const FADE: Duration = Duration::from_millis(220);
/// How far a new page rises while it fades in.
const RISE: f32 = 6.;

/// Where something that belongs at `to` (pixels) is drawn now. The first call is at `to`; later
/// ones travel there from wherever it is, keeping its speed when `to` changes on the way. Call it
/// while rendering, with an `id` of its own per value: `glide(("node-x", id), …)`.
pub fn glide<T: SpringTarget>(
    id: impl Into<ElementId>,
    to: T,
    window: &mut Window,
    cx: &mut App,
) -> T::Output {
    spring(id.into(), to, GLIDE, window, cx)
}

/// Puts the value `id` at `at` without any travel; the next [`glide`] or [`fill`] of the same `id`
/// starts there. For what the pointer moves itself, which must not lag behind it, and for
/// something new that comes out of something else.
pub fn place(id: impl Into<ElementId>, at: f32, window: &mut Window, cx: &mut App) -> f32 {
    spring(id.into(), at, GLIDE.with_travel(false), window, cx)
}

/// [`glide`] for a share of a whole, 0 to 1: how far a bar is filled now.
pub fn fill(id: impl Into<ElementId>, to: f32, window: &mut Window, cx: &mut App) -> f32 {
    spring(id.into(), to.clamp(0., 1.), FILL, window, cx)
}

/// `content` that opens and closes in height. It takes its parent's width, and is not built at
/// all while shut.
pub fn fold(
    id: impl Into<ElementId>,
    open: bool,
    window: &mut Window,
    cx: &mut App,
    content: impl FnOnce(&mut Window, &mut App) -> AnyElement,
) -> AnyElement {
    let id = id.into();
    let to = if open { 1. } else { 0. };
    let policy = Transition::new(FOLD).easing(Curve::EaseOut);
    let shown = transition(id.clone(), to, policy, window, cx);
    if !open && shown <= 0. {
        return div().into_any_element();
    }
    let content = content(window, cx);
    MotionReveal::new(id, shown, content).into_any_element()
}

/// How far a short change has come, eased from 0 to 1. It is 1 when first shown and starts again
/// from 0 each time `key` changes, so the caller blends from what it drew before to what is now.
pub fn once(
    id: impl Into<ElementId>,
    key: impl Hash,
    time: Duration,
    window: &mut Window,
    cx: &mut App,
) -> f32 {
    let (id, key) = (id.into(), hash(key));
    let seen = window.use_keyed_state(child(&id, "once-key"), cx, |_, _| (key, 0_u32));
    let (was, mut run) = *seen.read(cx);
    if was != key {
        run = run.wrapping_add(1).max(1);
        seen.update(cx, |s, _| *s = (key, run));
    }
    if run == 0 {
        return 1.;
    }
    let ends = [
        Keyframe::new(0., 0.).ease(Curve::EaseOut),
        Keyframe::new(1., 1.),
    ];
    // Two frames at 0 and 1 are always accepted.
    Keyframes::try_new(ends).map_or(1., |k| {
        let id = child(&id, format!("once-{run}"));
        animate_keyframes(id, &k, Timing::new(time), window, cx).value
    })
}

/// `element` fades in and rises a little, when first shown and each time `key` changes. The key
/// is what the page is about (a task's or an article's id), never something the store changes.
/// It moves by the element's `top`, so an element placed by its own `top` needs a wrapper.
pub fn fade_in<E>(id: impl Into<ElementId>, key: impl Hash, element: E) -> AnyElement
where
    E: IntoElement + Styled + 'static,
{
    let id = child(&id.into(), format!("fade-{}", hash(key)));
    let fade = Animation::new(FADE).with_easing(|t| 1. - (1. - t).powi(3));
    element
        .with_animation(id, fade, |e, v| e.opacity(v).top(px(RISE * (1. - v))))
        .into_any_element()
}

fn hash(key: impl Hash) -> u64 {
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    h.finish()
}

fn child(id: &ElementId, name: impl Into<SharedString>) -> ElementId {
    ElementId::NamedChild(id.clone().into(), name.into())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "motion_tests.rs"]
mod tests;
