//! Fits a picture into the width it gets (a narrow chat panel, Mac mini 12/22: the right side was
//! cut off with nothing to say so). It shrinks down to `SMALLEST`; what is still too wide
//! scrolls sideways under a scrollbar that is always there.
//!
//! The parts are laid out in `rems` of `REM`, so shrinking is one smaller rem size, and full size
//! is the person's text size.

use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, GlobalElementId,
    InspectorElementId, LayoutId, Pixels, Rems, ScrollHandle, SharedString, Style,
    TestSupportExt as _, Window, div, px, relative, rems, size,
};

use crate::t;

const REM: f32 = 16.;
/// Text of 12 px is still readable at 9.
const SMALLEST: f32 = 0.75;
/// Above and below the picture; the scrollbar lies in the lower one.
const MARGIN: f32 = 12.;

/// `v` px of the picture at full size.
pub fn unit(v: f32) -> Rems {
    rems(v / REM)
}

/// How large the picture being painted is: the person's text size, times how much it is shrunk.
pub fn scale(window: &Window) -> f32 {
    f32::from(window.rem_size()) / REM
}

pub struct Picture {
    pub width: f32,
    pub height: f32,
    pub parts: Vec<AnyElement>,
}

/// What a click on the picture does.
pub type Open = Box<dyn Fn(&mut App)>;

pub struct Fit {
    id: SharedString,
    scroll: ScrollHandle,
    /// The one to draw, then one to draw instead where the first does not fit.
    pictures: Vec<Picture>,
    open: Option<Open>,
}

impl Fit {
    pub fn new(
        id: String,
        pictures: Vec<Picture>,
        open: Option<Open>,
        window: &mut Window,
        cx: &mut App,
    ) -> Self {
        let id = SharedString::from(id);
        let key = ElementId::from(SharedString::from(format!("{id}-scroll")));
        let scroll = window.use_keyed_state(key, cx, |_, _| ScrollHandle::default());
        let scroll = scroll.read(cx).clone();
        Self {
            id,
            scroll,
            pictures,
            open,
        }
    }
}

/// Which of the pictures (their widths) to draw in `room`, and how much smaller.
fn choose(widths: &[f32], room: f32) -> (usize, f32) {
    let fits = |w: &f32| w * SMALLEST <= room;
    let narrowest = || {
        let all = widths.iter().enumerate();
        all.min_by(|a, b| a.1.total_cmp(b.1)).map_or(0, |(i, _)| i)
    };
    let i = widths.iter().position(fits).unwrap_or_else(narrowest);
    let scale = widths.get(i).map_or(1., |w| (room / w).clamp(SMALLEST, 1.));
    (i, scale)
}

fn sheet(
    id: SharedString,
    scroll: &ScrollHandle,
    picture: Picture,
    open: Option<Open>,
) -> AnyElement {
    div()
        .relative()
        .size_full()
        .child(
            div()
                .id(id)
                .test_support()
                .size_full()
                .flex()
                .overflow_x_scroll()
                .track_scroll(scroll)
                // Wheel scrolling stays vertical for the page; only a sideways swipe moves a
                // wide diagram, and it does not also scroll the page.
                .restrict_scroll_to_axis()
                .on_scroll(|ev, _, cx| {
                    let d = ev.delta.pixel_delta(px(REM));
                    if d.x.abs() > d.y.abs() {
                        cx.stop_propagation();
                    }
                })
                .when_some(open, |d, open| {
                    d.cursor_pointer()
                        .tooltip(|window, cx| {
                            Tooltip::new(t!("点开放大", "Open larger")).build(window, cx)
                        })
                        .on_click(move |_, _, cx| open(cx))
                })
                .py(px(MARGIN))
                .child(
                    div()
                        .id("diagram-canvas")
                        .test_support()
                        .relative()
                        .flex_none()
                        .mx_auto()
                        .w(unit(picture.width))
                        .h(unit(picture.height))
                        .children(picture.parts),
                ),
        )
        .child(Scrollbar::horizontal(scroll).mode(ScrollbarMode::Always))
        .into_any_element()
}

impl Element for Fit {
    type RequestLayoutState = ();
    type PrepaintState = Option<(Pixels, AnyElement)>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        _: &mut App,
    ) -> (LayoutId, ()) {
        let full = scale(window);
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let sizes: Vec<(f32, f32)> = self
            .pictures
            .iter()
            .map(|p| (p.width * full, p.height * full))
            .collect();
        let widths: Vec<f32> = sizes.iter().map(|s| s.0).collect();
        let id = window.request_measured_layout(style, move |known, room, _, _| {
            let room = known.width.or(match room.width {
                AvailableSpace::Definite(w) => Some(w),
                _ => None,
            });
            let width = room.map_or(widths.first().copied().unwrap_or(0.), f32::from);
            let (i, scale) = choose(&widths, width);
            let height = sizes.get(i).map_or(0., |s| s.1 * scale) + 2. * MARGIN;
            size(px(width), px(height))
        });
        (id, ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        (): &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let full = scale(window);
        let widths: Vec<f32> = self.pictures.iter().map(|p| p.width * full).collect();
        let (i, shrunk) = choose(&widths, f32::from(bounds.size.width));
        if i >= self.pictures.len() {
            return None;
        }
        let picture = self.pictures.swap_remove(i);
        let rem = px(REM * full * shrunk);
        let mut child = sheet(self.id.clone(), &self.scroll, picture, self.open.take());
        window.with_rem_size(Some(rem), |window| {
            child.layout_as_root(bounds.size.map(AvailableSpace::Definite), window, cx);
            child.prepaint_at(bounds.origin, window, cx);
        });
        Some((rem, child))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        (): &mut (),
        child: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        if let Some((rem, child)) = child {
            window.with_rem_size(Some(*rem), |window| child.paint(window, cx));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::choose;

    #[test]
    fn shrinks_then_takes_the_other_then_scrolls() {
        assert_eq!(choose(&[400., 200.], 500.), (0, 1.));
        assert_eq!(choose(&[400., 200.], 320.), (0, 0.8));
        assert_eq!(choose(&[400., 200.], 250.), (1, 1.));
        assert_eq!(choose(&[400., 200.], 100.), (1, 0.75));
        // Turning it round would only make it wider.
        assert_eq!(choose(&[400., 600.], 100.), (0, 0.75));
    }
}
