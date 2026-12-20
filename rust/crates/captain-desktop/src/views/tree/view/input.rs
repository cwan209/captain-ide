//! Keyboard, wheel and drag input of the tree view.

use gpui_kit::{
    Context, KeyDownEvent, MouseDownEvent, MouseMoveEvent, MouseUpEvent, ScrollEvent, Window, px,
};

use super::TreeView;
use crate::views::tree::nav::Dir;

/// One wheel notch or trackpad step zooms by this much.
const ZOOM_STEP: f32 = 1.1;

impl TreeView {
    pub(super) fn key_down(&mut self, ev: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let m = &ev.keystroke.modifiers;
        // ⌘0 is Home and ⌘[ ⌘] are history: the app's, not ours.
        if m.platform || m.control || m.alt {
            return;
        }
        let centre = (self.view.size.0 / 2., self.view.size.1 / 2.);
        match ev.keystroke.key.as_str() {
            "up" => self.step(Dir::Up, cx),
            "down" => self.step(Dir::Down, cx),
            "left" if !self.list => self.step(Dir::Left, cx),
            "right" if !self.list => self.step(Dir::Right, cx),
            "enter" => {
                if let Some(id) = self.selected.clone() {
                    self.open(&id, cx);
                }
            }
            "f" => self.fit(cx),
            "v" => self.toggle_list(cx),
            "+" | "=" => self.zoom(ZOOM_STEP * ZOOM_STEP, centre, cx),
            "-" => self.zoom(1. / (ZOOM_STEP * ZOOM_STEP), centre, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    pub(super) fn wheel(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<Self>) {
        if self.list {
            return;
        }
        let d = ev.delta.pixel_delta(px(16.));
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        if ev.modifiers.platform || ev.modifiers.control {
            let at = self.local(ev.position, window);
            let factor = if dy > 0. { ZOOM_STEP } else { 1. / ZOOM_STEP };
            if dy != 0. {
                self.zoom(factor, at, cx);
            }
        } else {
            let (_, l) = self.shown();
            self.view.pan_by(dx, dy, l.size());
            cx.notify();
        }
        cx.stop_propagation();
    }

    pub(super) fn drag_start(
        &mut self,
        ev: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus, cx);
        self.drag = Some(ev.position);
    }

    pub(super) fn drag_move(
        &mut self,
        ev: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(from) = self.drag else {
            return;
        };
        if ev.pressed_button.is_none() {
            self.drag = None;
            return;
        }
        let d = ev.position - from;
        self.drag = Some(ev.position);
        let (_, l) = self.shown();
        self.view.pan_by(f32::from(d.x), f32::from(d.y), l.size());
        cx.notify();
    }

    pub(super) fn drag_end(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.drag = None;
    }

    /// A window point in the diagram area's own coordinates. The area starts at the view's
    /// top-left, so the window origin of the last paint is enough.
    fn local(&self, p: gpui_kit::Point<gpui_kit::Pixels>, _: &Window) -> (f32, f32) {
        let o = self.origin.get();
        (f32::from(p.x) - o.0, f32::from(p.y) - o.1)
    }
}
