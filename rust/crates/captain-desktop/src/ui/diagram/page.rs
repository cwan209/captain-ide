//! One diagram on its own, as large as the person wants it: a drag moves it, ⌘ with the wheel or a
//! pinch zooms at the pointer (Luke 12/23). It is laid out anew at each size, so it stays sharp.

use std::sync::Arc;

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, AvailableSpace, Bounds, Element, ElementId, Entity, GlobalElementId,
    InspectorElementId, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, PinchEvent, Pixels,
    Point, ScrollEvent, Style, TestSupportExt as _, Window, div, point, px, relative,
};

use super::fit::{Picture, scale, unit};
use super::view::Drawing;
use super::zoom::{Pair, Zoom};
use crate::t;
use crate::ui::parts;
use crate::ui::tone::Tone;

const REM: f32 = 16.;
/// One click on +.
const STEP: f32 = 1.25;
/// So many px of the wheel make the picture about e times as large.
const WHEEL: f32 = 300.;

#[allow(missing_debug_implementations)] // the drawing can be long
pub struct DiagramPage {
    drawing: Arc<Drawing>,
    zoom: Zoom,
    /// Where the pointer was last while it drags.
    held: Option<Point<Pixels>>,
    /// As last laid out: where the picture's window is, and the picture at full size.
    window: Bounds<Pixels>,
    picture: Pair,
}

impl DiagramPage {
    #[must_use]
    pub fn new(drawing: Arc<Drawing>) -> Self {
        Self {
            drawing,
            zoom: Zoom::default(),
            held: None,
            window: Bounds::default(),
            picture: (1., 1.),
        }
    }

    #[must_use]
    pub fn name(&self) -> &'static str {
        match *self.drawing {
            Drawing::Flow(_) => t!("流程图", "Flowchart"),
            Drawing::Sequence(_) => t!("时序图", "Sequence diagram"),
        }
    }

    fn size(&self) -> Pair {
        let size = self.window.size;
        (f32::from(size.width), f32::from(size.height))
    }

    /// At a point of the app's window, else at the middle of the picture's.
    fn zoom(&mut self, factor: f32, at: Option<Point<Pixels>>, cx: &mut Context<Self>) {
        let at = at.unwrap_or_else(|| self.window.center()) - self.window.origin;
        let (size, picture) = (self.size(), self.picture);
        let around = (f32::from(at.x), f32::from(at.y));
        self.zoom.by(factor, around, size, picture);
        cx.notify();
    }

    fn drag(&mut self, by: Point<Pixels>, cx: &mut Context<Self>) {
        let (size, picture) = (self.size(), self.picture);
        let by = (f32::from(by.x), f32::from(by.y));
        self.zoom.drag(by, size, picture);
        cx.notify();
    }

    fn scrolled(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        let by = ev.delta.pixel_delta(px(REM));
        if ev.modifiers.secondary(cx) || ev.modifiers.control {
            let factor = (f32::from(by.y) / WHEEL).exp();
            self.zoom(factor, Some(ev.position), cx);
        } else {
            self.drag(by, cx);
        }
    }

    fn moved(&mut self, ev: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.held else {
            return;
        };
        // Let go outside the app.
        if ev.pressed_button != Some(MouseButton::Left) {
            self.held = None;
            return;
        }
        self.held = Some(ev.position);
        self.drag(ev.position - from, cx);
    }

    fn bar(cx: &mut Context<Self>) -> impl IntoElement {
        let hint = t!(
            "拖动移动，⌘ 滚轮或双指缩放",
            "Drag to move; ⌘ wheel or pinch to zoom"
        );
        h_flex()
            .flex_none()
            .flex_wrap()
            .w_full()
            .px_4()
            .py_2()
            .gap_2()
            .border_b_1()
            .border_color(Tone::Border.hsla(cx))
            .child(
                parts::secondary("diagram-smaller", "−", cx)
                    .tooltip(t!("缩小", "Smaller"))
                    .on_click(cx.listener(|this, _, _, cx| this.zoom(1. / STEP, None, cx))),
            )
            .child(
                parts::secondary("diagram-larger", "+", cx)
                    .tooltip(t!("放大", "Larger"))
                    .on_click(cx.listener(|this, _, _, cx| this.zoom(STEP, None, cx))),
            )
            .child(
                parts::secondary("diagram-fit", t!("适合窗口", "Fit"), cx).on_click(cx.listener(
                    |this, _, _, cx| {
                        this.zoom.fit();
                        cx.notify();
                    },
                )),
            )
            .child(div().text_xs().text_color(Tone::Muted.hsla(cx)).child(hint))
    }
}

impl Render for DiagramPage {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let sheet = Sheet {
            page: cx.entity(),
            picture: Some(self.drawing.picture(window, cx)),
        };
        let let_go = cx.listener(|this, _: &gpui_kit::MouseUpEvent, _, _| this.held = None);
        let let_go_out = cx.listener(|this, _: &gpui_kit::MouseUpEvent, _, _| this.held = None);
        v_flex().size_full().child(Self::bar(cx)).child(
            div()
                .id("diagram-window")
                .test_support()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .map(|d| {
                    if self.held.is_some() {
                        d.cursor_grabbing()
                    } else {
                        d.cursor_grab()
                    }
                })
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                        // The panel would take the keyboard, and has nothing to type in.
                        window.prevent_default();
                        this.held = Some(ev.position);
                        cx.notify();
                    }),
                )
                .on_mouse_move(cx.listener(Self::moved))
                .on_mouse_up(MouseButton::Left, let_go)
                .on_mouse_up_out(MouseButton::Left, let_go_out)
                .on_scroll(cx.listener(Self::scrolled))
                .on_pinch(cx.listener(|this, ev: &PinchEvent, _, cx| {
                    this.zoom(1. + ev.delta.max(-0.9), Some(ev.position), cx);
                }))
                .child(sheet),
        )
    }
}

/// The picture at its place in the space it gets, laid out at its size.
struct Sheet {
    page: Entity<DiagramPage>,
    picture: Option<Picture>,
}

impl Element for Sheet {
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
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = relative(1.).into();
        (window.request_layout(style, [], cx), ())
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
        let picture = self.picture.take()?;
        let full = scale(window);
        let place = self.page.update(cx, |page, _| {
            page.window = bounds;
            page.picture = (picture.width * full, picture.height * full);
            page.zoom.place(page.size(), page.picture)
        });
        let rem = px(REM * full * place.scale);
        let mut child = div()
            .id("diagram-sheet")
            .test_support()
            .relative()
            .w(unit(picture.width))
            .h(unit(picture.height))
            .children(picture.parts)
            .into_any_element();
        window.with_rem_size(Some(rem), |window| {
            child.layout_as_root(AvailableSpace::min_size(), window, cx);
            let at = point(px(place.at.0), px(place.at.1));
            child.prepaint_at(bounds.origin + at, window, cx);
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
