//! A line that can be dragged shows a short grip all the time. gpui-kit's own shows only under the
//! pointer, and a bare hairline looked fixed (Luke 12/25).

use std::rc::Rc;

use gpui_kit::base::ResizeHandleRenderer;
use gpui_kit::component::resizable::resize_handle_appearance;
use gpui_kit::prelude::*;
use gpui_kit::{Axis, div, px};

use super::tone::Tone;

const LONG: f32 = 28.;
const THICK: f32 = 3.;

/// gpui-kit's line, which answers the pointer, with the grip on it.
#[must_use]
pub fn appearance() -> ResizeHandleRenderer {
    let line = resize_handle_appearance();
    Rc::new(move |handle, window, cx| {
        let line = line(handle, window, cx)?;
        let pill = div()
            .flex_none()
            .rounded_full()
            .bg(Tone::Muted.hsla(cx))
            .opacity(0.5);
        // Centred on the one-pixel line.
        let off = px((THICK - 1.) / -2.);
        let grip = div().absolute().flex().items_center().justify_center();
        let (whole, grip) = if handle.axis() == Axis::Horizontal {
            (
                div().w(px(1.)).h_full(),
                grip.top_0()
                    .bottom_0()
                    .left(off)
                    .child(pill.w(px(THICK)).h(px(LONG))),
            )
        } else {
            (
                div().h(px(1.)).w_full(),
                grip.left_0()
                    .right_0()
                    .top(off)
                    .child(pill.h(px(THICK)).w(px(LONG))),
            )
        };
        let whole = whole.relative().flex_none().child(line).child(grip);
        Some(whole.into_any_element())
    })
}
