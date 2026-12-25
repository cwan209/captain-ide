//! Keyboard, wheel and drag on the picture.

use gpui_kit::{
    ClickEvent, Context, KeyDownEvent, MouseDownEvent, MouseMoveEvent, ScrollEvent, Window, px,
};

use super::{Drag, TreeView};

/// One wheel notch or trackpad step zooms by this much; a key or button by [`ZOOM`].
const NOTCH: f32 = 1.1;
pub(super) const ZOOM: f32 = 1.25;
/// A press that moved less is still a click.
const STILL: f32 = 4.;

impl TreeView {
    pub(super) fn key_down(
        &mut self,
        ev: &KeyDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let m = &ev.keystroke.modifiers;
        // ⌘0 is Home and ⌘[ ⌘] are history: the app's, not ours. What is typed into a card beside
        // the picture is not ours either.
        if m.platform || m.control || m.alt || !self.focus.is_focused(window) {
            return;
        }
        let chosen = self.selected.clone();
        if self.lists(cx) && self.list_key(ev.keystroke.key.as_str(), cx) {
            cx.stop_propagation();
            return;
        }
        match ev.keystroke.key.as_str() {
            "up" => self.step((0., -1.), cx),
            "down" => self.step((0., 1.), cx),
            "left" => self.step((-1., 0.), cx),
            "right" => self.step((1., 0.), cx),
            "enter" => {
                if let Some(id) = chosen {
                    self.enter(&id, cx);
                }
            }
            "space" => {
                if let Some(id) = chosen {
                    self.toggle(&id, cx);
                    self.select(&id, cx);
                }
            }
            "escape" if chosen.is_some() => self.choose(None, cx),
            "f" => self.look(None, cx),
            "+" | "=" => self.zoom(ZOOM, None, cx),
            "-" => self.zoom(1. / ZOOM, None, cx),
            _ => return,
        }
        cx.stop_propagation();
    }

    /// Chooses the nearest card that way; the main task when nothing is chosen yet.
    fn step(&mut self, way: (f32, f32), cx: &mut Context<Self>) {
        let p = self.picture();
        let here = self.selected.as_deref().and_then(|id| p.card_at(id));
        let Some(here) = here else {
            let root = self.root.clone();
            return self.select(&root, cx);
        };
        let here = here.middle();
        let next = p
            .items
            .iter()
            .filter_map(|item| {
                let there = p.card_at(&item.id)?.middle();
                let (dx, dy) = (there.0 - here.0, there.1 - here.1);
                let along = dx * way.0 + dy * way.1;
                let beside = (dx * way.1).abs() + (dy * way.0).abs();
                (along > 1.).then_some((along + 2. * beside, &item.id))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, id)| id.clone());
        if let Some(id) = next {
            self.select(&id, cx);
        }
    }

    /// Zooms about a point of the picture, its middle when none.
    pub(super) fn zoom(&mut self, by: f32, at: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let scene = self.scene();
        let at = at.unwrap_or((scene.area.0 / 2., scene.area.1 / 2.));
        self.camera.zoom(by, at, &scene);
        cx.notify();
    }

    fn pan(&mut self, dx: f32, dy: f32, cx: &mut Context<Self>) {
        let scene = self.scene();
        self.camera.pan(dx, dy, &scene);
        self.direct = true;
        cx.notify();
    }

    pub(super) fn wheel(&mut self, ev: &ScrollEvent, _: &mut Window, cx: &mut Context<Self>) {
        let d = ev.delta.pixel_delta(px(16.));
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        if !(ev.modifiers.platform || ev.modifiers.control) {
            self.pan(dx, dy, cx);
        } else if dy != 0. {
            let o = self.area.get();
            let at = (
                f32::from(ev.position.x) - o.x,
                f32::from(ev.position.y) - o.y,
            );
            self.zoom(if dy > 0. { NOTCH } else { 1. / NOTCH }, Some(at), cx);
            self.direct = true;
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
        self.drag = Some(Drag {
            last: ev.position,
            moved: false,
        });
    }

    pub(super) fn drag_move(
        &mut self,
        ev: &MouseMoveEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if ev.pressed_button.is_none() {
            self.drag = None;
        }
        let Some(drag) = &mut self.drag else { return };
        let d = ev.position - drag.last;
        let (dx, dy) = (f32::from(d.x), f32::from(d.y));
        if !drag.moved && dx.hypot(dy) < STILL {
            return;
        }
        drag.moved = true;
        drag.last = ev.position;
        self.pan(dx, dy, cx);
    }

    /// The click that is ending was a drag of the picture.
    pub(super) fn dragged(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.moved)
    }

    /// Beside the cards: closes the details, twice shows everything.
    pub(super) fn click_beside(&mut self, ev: &ClickEvent, _: &mut Window, cx: &mut Context<Self>) {
        if self.dragged() {
            return;
        }
        if ev.click_count() >= 2 {
            self.look(None, cx);
        } else {
            self.choose(None, cx);
        }
    }
}
