//! Zoom and pan over the diagram, in plain numbers: content coordinates are the layout's (scale
//! 1), screen coordinates are pixels inside the diagram's area. Only boxes that meet the visible
//! area are built, so a tree of thousands of nodes costs what is on screen.

/// A rectangle, in content or screen pixels.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    #[must_use]
    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.x + self.w && y >= self.y && y < self.y + self.h
    }

    #[must_use]
    pub fn meets(&self, o: &Rect) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}

pub const MIN_SCALE: f32 = 0.25;
pub const MAX_SCALE: f32 = 2.0;
/// Fitting never shrinks past readable titles: below this a wide tree is all shapes (Mac mini, 31
/// nodes fitted to 25%), so a bigger tree fits what it can and is panned.
pub const FIT_MIN_SCALE: f32 = 0.5;
/// A small tree grows this far to fill the canvas (#658: three boxes in a corner at 100%, the
/// rest empty) but no more: past it boxes only look bloated.
pub const FIT_MAX_SCALE: f32 = 1.5;

/// How much of a box to draw: text stops being readable below about half size.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Detail {
    /// Shape, title, state and meta line.
    Full,
    /// Shape and title.
    Title,
    /// Shape only (a far-out overview).
    Shape,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Viewport {
    pub scale: f32,
    /// The content point at the area's top-left corner.
    pub origin: (f32, f32),
    /// The area's size in screen pixels.
    pub size: (f32, f32),
}

impl Default for Viewport {
    fn default() -> Self {
        Self {
            scale: 1.0,
            origin: (0.0, 0.0),
            size: (800.0, 600.0),
        }
    }
}

impl Viewport {
    #[must_use]
    pub fn to_screen(&self, r: Rect) -> Rect {
        Rect {
            x: (r.x - self.origin.0) * self.scale,
            y: (r.y - self.origin.1) * self.scale,
            w: r.w * self.scale,
            h: r.h * self.scale,
        }
    }

    #[must_use]
    pub fn to_content(&self, x: f32, y: f32) -> (f32, f32) {
        (
            x / self.scale + self.origin.0,
            y / self.scale + self.origin.1,
        )
    }

    /// The part of the content the area shows.
    #[must_use]
    pub fn visible(&self) -> Rect {
        Rect {
            x: self.origin.0,
            y: self.origin.1,
            w: self.size.0 / self.scale,
            h: self.size.1 / self.scale,
        }
    }

    /// Indices of the boxes worth building this frame.
    #[must_use]
    pub fn cull(&self, boxes: &[Rect]) -> Vec<usize> {
        let v = self.visible();
        boxes
            .iter()
            .enumerate()
            .filter(|(_, b)| b.meets(&v))
            .map(|(i, _)| i)
            .collect()
    }

    /// Zooms by `factor` keeping the content under the screen point `at` where it is, as a
    /// trackpad pinch or ⌘-scroll expects.
    pub fn zoom_at(&mut self, factor: f32, at: (f32, f32)) {
        let before = self.to_content(at.0, at.1);
        self.scale = (self.scale * factor).clamp(MIN_SCALE, MAX_SCALE);
        self.origin = (before.0 - at.0 / self.scale, before.1 - at.1 / self.scale);
    }

    /// Pans by a screen-pixel delta (a scroll or a drag), staying within the content plus one
    /// area of slack, so the tree can't be lost off screen.
    pub fn pan_by(&mut self, dx: f32, dy: f32, content: (f32, f32)) {
        self.origin.0 -= dx / self.scale;
        self.origin.1 -= dy / self.scale;
        self.clamp(content);
    }

    pub fn clamp(&mut self, content: (f32, f32)) {
        let v = self.visible();
        let lo = (-v.w / 2.0, -v.h / 2.0);
        let hi = (content.0 - v.w / 2.0, content.1 - v.h / 2.0);
        self.origin.0 = self.origin.0.clamp(lo.0, hi.0.max(lo.0));
        self.origin.1 = self.origin.1.clamp(lo.1, hi.1.max(lo.1));
    }

    /// Scales so all of `content` fits (within [`FIT_MIN_SCALE`]..[`FIT_MAX_SCALE`]). A tree
    /// that fits is centred; a bigger one starts at its top-left.
    pub fn fit(&mut self, content: (f32, f32)) {
        let s = (self.size.0 / content.0.max(1.0)).min(self.size.1 / content.1.max(1.0));
        self.scale = s.clamp(FIT_MIN_SCALE, FIT_MAX_SCALE);
        let v = self.visible();
        self.origin = (
            ((content.0 - v.w) / 2.0).min(0.0),
            ((content.1 - v.h) / 2.0).min(0.0),
        );
    }

    /// Scrolls the least that brings `r` (content) into view; its top-left wins when it can't fit.
    pub fn follow(&mut self, r: Rect) {
        let v = self.visible();
        let pad = 16.0 / self.scale;
        if r.x + r.w + pad > v.x + v.w {
            self.origin.0 = r.x + r.w + pad - v.w;
        }
        if r.x - pad < self.origin.0 {
            self.origin.0 = r.x - pad;
        }
        if r.y + r.h + pad > v.y + v.h {
            self.origin.1 = r.y + r.h + pad - v.h;
        }
        if r.y - pad < self.origin.1 {
            self.origin.1 = r.y - pad;
        }
    }

    #[must_use]
    pub fn detail(&self) -> Detail {
        if self.scale >= 0.75 {
            Detail::Full
        } else if self.scale >= 0.45 {
            Detail::Title
        } else {
            Detail::Shape
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: (f32, f32), b: (f32, f32)) -> bool {
        (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
    }

    #[test]
    fn zoom_keeps_the_point_under_the_pointer() {
        let mut v = Viewport {
            origin: (100.0, 50.0),
            ..Viewport::default()
        };
        let at = (300.0, 200.0);
        let before = v.to_content(at.0, at.1);
        v.zoom_at(1.5, at);
        assert!(close(v.to_content(at.0, at.1), before));
        v.zoom_at(100.0, at);
        assert!((v.scale - MAX_SCALE).abs() < f32::EPSILON);
        assert!(close(v.to_content(at.0, at.1), before));
        v.zoom_at(0.0001, at);
        assert!((v.scale - MIN_SCALE).abs() < f32::EPSILON);
        assert_eq!(v.detail(), Detail::Shape);
    }

    #[test]
    fn only_boxes_in_view_are_built() {
        let v = Viewport {
            size: (400.0, 300.0),
            ..Viewport::default()
        };
        let b = |x: f32, y: f32| Rect {
            x,
            y,
            w: 100.0,
            h: 50.0,
        };
        let boxes: Vec<Rect> = (0..10_000)
            .map(|i| {
                let i = u16::try_from(i % 1000).unwrap_or(0);
                b(f32::from(i) * 120.0, 0.0)
            })
            .collect();
        let seen = v.cull(&boxes);
        // Four per row of 1000 meet x < 400 (0, 120, 240, 360), ten rows stacked on y = 0.
        assert_eq!(seen.len(), 40);
    }

    #[test]
    fn pan_stays_near_the_content_and_follow_brings_a_box_back() {
        let mut v = Viewport {
            size: (400.0, 300.0),
            ..Viewport::default()
        };
        v.pan_by(-1e6, -1e6, (2000.0, 1000.0));
        assert!(close(v.origin, (1800.0, 850.0)));
        v.pan_by(1e6, 1e6, (2000.0, 1000.0));
        assert!(close(v.origin, (-200.0, -150.0)));
        let target = Rect {
            x: 1500.0,
            y: 700.0,
            w: 168.0,
            h: 56.0,
        };
        v.follow(target);
        let s = v.to_screen(target);
        assert!(
            s.x >= 0.0 && s.x + s.w <= 400.0 && s.y >= 0.0 && s.y + s.h <= 300.0,
            "{s:?}"
        );
    }

    #[test]
    fn fit_shows_the_whole_tree_and_centres_a_small_one() {
        let mut v = Viewport {
            size: (400.0, 300.0),
            ..Viewport::default()
        };
        v.fit((500.0, 400.0));
        assert!((v.scale - 0.75).abs() < f32::EPSILON);
        // Too big to fit with readable titles: stays at titles and is panned.
        v.fit((1600.0, 600.0));
        assert!((v.scale - FIT_MIN_SCALE).abs() < f32::EPSILON);
        assert_eq!(v.detail(), Detail::Title);
        assert_eq!(v.origin, (0.0, 0.0));
        // Small: grows to fill, no more than FIT_MAX_SCALE, and sits in the middle.
        v.fit((100.0, 100.0));
        assert!((v.scale - FIT_MAX_SCALE).abs() < f32::EPSILON);
        assert_eq!(v.detail(), Detail::Full);
        let s = v.to_screen(Rect {
            x: 0.0,
            y: 0.0,
            w: 100.0,
            h: 100.0,
        });
        assert!((s.x + s.w / 2.0 - 200.0).abs() < 0.01, "{s:?}");
        assert!((s.y + s.h / 2.0 - 150.0).abs() < 0.01, "{s:?}");
        v.fit((300.0, 100.0));
        assert!((v.scale - 400.0 / 300.0).abs() < 0.001);
    }
}
