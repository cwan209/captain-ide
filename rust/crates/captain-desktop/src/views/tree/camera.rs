//! Which part of the tree is on screen and how large. The picture's own aim (all of it, or the
//! task looked at) is worked out new each time, so it follows when frames open; what the person
//! panned and zoomed comes on top.

use super::shape::{Flow, Rect};

pub const MIN_SCALE: f32 = 0.25;
pub const MAX_SCALE: f32 = 2.;
/// Aiming never shrinks past readable titles; a larger tree is moved around in instead.
const SMALLEST: f32 = 0.5;
/// A task looked at may grow a little past its size, the whole tree not.
const CLOSE: f32 = 1.12;
/// Kept free around the picture: at the sides, and for the buttons over it.
const SIDES: f32 = 40.;
const BARS: f32 = 112.;
/// This much of the tree stays on screen however far it is moved.
const KEEP: f32 = 80.;

/// Content pixel (0, 0) is at (`x`, `y`) on screen, `scale` times its size.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct View {
    pub x: f32,
    pub y: f32,
    pub scale: f32,
}

impl View {
    #[must_use]
    pub fn on_screen(&self, r: Rect) -> Rect {
        Rect {
            x: r.x * self.scale + self.x,
            y: r.y * self.scale + self.y,
            w: r.w * self.scale,
            h: r.h * self.scale,
        }
    }
}

/// What the person did to the view since it last aimed by itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pan: (f32, f32),
    zoom: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            pan: (0., 0.),
            zoom: 1.,
        }
    }
}

/// What there is to look at: the whole tree, the part aimed at, and the area on screen.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scene {
    pub all: Rect,
    /// The task looked at, when it is not the whole tree.
    pub at: Option<Rect>,
    pub area: (f32, f32),
    pub flow: Flow,
    /// The app's text size, 1 when normal: how large a card is that has all the room it needs.
    pub text: f32,
}

impl Camera {
    #[must_use]
    pub fn view(&self, s: &Scene) -> View {
        let v = self.unheld(s);
        // Never lost off screen, also when the tree shrank since.
        let r = v.on_screen(s.all);
        let held = |at: f32, size: f32, area: f32| {
            at.clamp(
                KEEP.min(size) - size,
                (area - KEEP.min(size)).max(KEEP.min(size) - size),
            )
        };
        View {
            x: v.x + held(r.x, r.w, s.area.0) - r.x,
            y: v.y + held(r.y, r.h, s.area.1) - r.y,
            ..v
        }
    }

    fn unheld(&self, s: &Scene) -> View {
        let eye = s.at.unwrap_or(s.all);
        let most = s.text * if s.at.is_some() { CLOSE } else { 1. };
        let room = ((s.area.0 - SIDES) / eye.w.max(1.)).min((s.area.1 - BARS) / eye.h.max(1.));
        let fits = room.clamp(SMALLEST * s.text, most);
        let scale = (fits * self.zoom).clamp(MIN_SCALE, MAX_SCALE);
        let middle = eye.middle();
        let mut x = s.area.0 / 2. - middle.0 * scale;
        let mut y = s.area.1 / 2. - middle.1 * scale;
        // Too large even so: show the end the work runs to, where the main task is.
        let (wide, high) = (eye.w * scale, eye.h * scale);
        match s.flow {
            Flow::Across if wide > s.area.0 => {
                x = s.area.0 - SIDES / 2. - (eye.x + eye.w) * scale;
            }
            Flow::Down if high > s.area.1 => {
                y = s.area.1 - BARS / 2. - (eye.y + eye.h) * scale;
            }
            _ => {}
        }
        View {
            x: x + self.pan.0,
            y: y + self.pan.1,
            scale,
        }
    }

    /// Moves the picture by screen pixels.
    pub fn pan(&mut self, dx: f32, dy: f32, s: &Scene) {
        let v = self.view(s);
        self.put(
            View {
                x: v.x + dx,
                y: v.y + dy,
                ..v
            },
            s,
        );
    }

    /// Zooms by `factor`; what is under the screen point `at` stays there.
    pub fn zoom(&mut self, factor: f32, at: (f32, f32), s: &Scene) {
        let v = self.view(s);
        let scale = (v.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        self.zoom *= scale / v.scale;
        let grown = scale / v.scale;
        self.put(
            View {
                x: at.0 - (at.0 - v.x) * grown,
                y: at.1 - (at.1 - v.y) * grown,
                scale,
            },
            s,
        );
    }

    /// Moves the least that shows `r` (content), with `right` pixels at that side covered.
    pub fn show(&mut self, r: Rect, right: f32, s: &Scene) {
        const EDGE: f32 = 24.;
        let v = self.view(s);
        let r = v.on_screen(r);
        let by = |at: f32, size: f32, area: f32| {
            let end = area - EDGE;
            let back = if at + size > end { end - at - size } else { 0. };
            // The near edge wins when it can't all show.
            if at + back < EDGE { EDGE - at } else { back }
        };
        let (dx, dy) = (by(r.x, r.w, s.area.0 - right), by(r.y, r.h, s.area.1));
        if dx != 0. || dy != 0. {
            self.pan(dx, dy, s);
        }
    }

    fn put(&mut self, want: View, s: &Scene) {
        let own = Self {
            pan: (0., 0.),
            zoom: self.zoom,
        }
        .unheld(s);
        self.pan = (want.x - own.x, want.y - own.y);
        // What the edges held back is not kept, or moving back would seem stuck.
        let held = self.view(s);
        self.pan = (held.x - own.x, held.y - own.y);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scene(w: f32, h: f32) -> Scene {
        Scene {
            all: Rect {
                x: -w / 2.,
                y: -h / 2.,
                w,
                h,
            },
            at: None,
            area: (1000., 700.),
            flow: Flow::Across,
            text: 1.,
        }
    }

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 0.01
    }

    #[test]
    fn a_small_tree_is_centred_at_its_size_and_a_task_looked_at_fills_the_view() {
        let mut s = scene(400., 300.);
        let c = Camera::default();
        assert_eq!(
            c.view(&s),
            View {
                x: 500.,
                y: 350.,
                scale: 1.
            }
        );
        s.at = Some(Rect {
            x: 100.,
            y: 0.,
            w: 100.,
            h: 100.,
        });
        let v = c.view(&s);
        assert!(close(v.scale, CLOSE));
        let r = v.on_screen(s.at.unwrap());
        assert!(close(r.middle().0, 500.) && close(r.middle().1, 350.));
    }

    #[test]
    fn larger_text_draws_a_small_tree_larger_and_keeps_a_big_one_readable() {
        let scale = |w: f32, text: f32| {
            let s = Scene {
                text,
                ..scene(w, 300.)
            };
            Camera::default().view(&s).scale
        };
        assert!(close(scale(400., 1.4), 1.4) && close(scale(400., 0.8), 0.8));
        // As large as the room allows, but not below what can be read.
        assert!(close(scale(960., 1.4), 1.));
        assert!(close(scale(4000., 1.4), SMALLEST * 1.4));
    }

    #[test]
    fn a_tree_too_large_to_read_shows_its_main_task() {
        let s = scene(4000., 600.);
        let v = Camera::default().view(&s);
        assert!(close(v.scale, SMALLEST));
        let r = v.on_screen(s.all);
        assert!(r.x < 0. && r.x + r.w < 1000. && r.x + r.w > 900., "{r:?}");
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer_and_stops_at_its_limits() {
        let s = scene(900., 600.);
        let mut c = Camera::default();
        let before = c.view(&s);
        let at = (300., 200.);
        let content = |v: View| ((at.0 - v.x) / v.scale, (at.1 - v.y) / v.scale);
        c.zoom(1.5, at, &s);
        let after = c.view(&s);
        assert!(close(after.scale, before.scale * 1.5));
        assert!(close(content(before).0, content(after).0));
        assert!(close(content(before).1, content(after).1));
        c.zoom(100., at, &s);
        assert!(close(c.view(&s).scale, MAX_SCALE));
        c.zoom(0.0001, at, &s);
        assert!(close(c.view(&s).scale, MIN_SCALE));
    }

    #[test]
    fn the_tree_cannot_be_lost_and_comes_back_at_once() {
        let s = scene(400., 300.);
        let mut c = Camera::default();
        c.pan(1e6, 0., &s);
        let far = c.view(&s).on_screen(s.all);
        assert!(close(far.x, 1000. - KEEP), "{far:?}");
        c.pan(-10., 0., &s);
        assert!(close(c.view(&s).on_screen(s.all).x, far.x - 10.));
    }

    #[test]
    fn showing_a_card_moves_only_as_far_as_needed() {
        let s = scene(900., 300.);
        let mut c = Camera::default();
        let card = Rect {
            x: 250.,
            y: 0.,
            w: 188.,
            h: 98.,
        };
        c.show(card, 0., &s);
        assert_eq!(c, Camera::default());
        c.show(card, 350., &s);
        let r = c.view(&s).on_screen(card);
        assert!(close(r.x + r.w, 1000. - 350. - 24.), "{r:?}");
    }
}
