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
//! - **A short one-off** (a card opens, a bar grows to its new length): `with_animation` or
//!   `with_spring` without `repeat`. It redraws the window while it runs, so keep it well under a
//!   second and never start it again by itself, from a timer or from every store change.
//! - **A clock or counter**: `cx.notify()` once a second, only while it is on screen.
//!
//! `motion_scan.rs` finds the endless kinds in the source; `tests/redraws_ui.rs` counts redraws on
//! every page. A new page or a new moving part goes in there.

use std::time::Duration;

use gpui_kit::component::{IconName, IconNamed as _};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Easing, Hsla, Pixels, SharedString, TimedTransformation, Transformation, div,
    point, px, svg,
};

/// Smooth enough for small marks, and half the frames of a 60 Hz screen (a quarter of a 120 Hz one).
const FPS: f32 = 30.;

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
