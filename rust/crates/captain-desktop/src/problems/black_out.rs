//! Blacking out parts of a picture. The pixels themselves are painted over before the picture is
//! first written, so no copy of what was under a box is left on disk or in the PDF.

use image::{Rgba, RgbaImage};

/// A dragged box, in fractions of the picture (0–1), so it does not depend on how large the
/// picture was shown.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Area {
    /// The box between two corners, in any order, cut to the picture. `None` for a mere click.
    #[must_use]
    pub fn between(a: (f32, f32), b: (f32, f32)) -> Option<Self> {
        let cut = |v: f32| v.clamp(0., 1.);
        let (x0, x1) = (cut(a.0.min(b.0)), cut(a.0.max(b.0)));
        let (y0, y1) = (cut(a.1.min(b.1)), cut(a.1.max(b.1)));
        let (w, h) = (x1 - x0, y1 - y0);
        (w > 0.003 && h > 0.003).then_some(Self { x: x0, y: y0, w, h })
    }
}

/// Paints every area black. Edges round outwards: a sliver left over could still be read.
pub fn paint(picture: &mut RgbaImage, areas: &[Area]) {
    let (w, h) = picture.dimensions();
    for a in areas {
        let (x0, x1) = span(a.x, a.w, w);
        let (y0, y1) = span(a.y, a.h, h);
        for y in y0..y1 {
            for x in x0..x1 {
                picture.put_pixel(x, y, Rgba([0, 0, 0, 255]));
            }
        }
    }
}

#[allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)] // fractions of a picture a few thousand pixels wide, never negative
fn span(from: f32, len: f32, size: u32) -> (u32, u32) {
    let start = (from * size as f32).floor() as u32;
    let end = ((from + len) * size as f32).ceil() as u32;
    (start.min(size), end.min(size))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_is_the_same_from_any_corner_and_stays_in_the_picture() {
        let a = Area::between((0.5, 0.2), (0.1, 0.6)).unwrap();
        let b = Area::between((0.1, 0.6), (0.5, 0.2)).unwrap();
        assert_eq!(a, b);
        let out = Area::between((-1., -1.), (2., 0.5)).unwrap();
        assert_eq!((out.x, out.y, out.w, out.h), (0., 0., 1., 0.5));
        assert_eq!(Area::between((0.3, 0.3), (0.3, 0.3)), None);
    }

    #[test]
    fn the_pixels_under_a_box_are_gone_and_the_rest_stays() {
        let white = Rgba([255, 255, 255, 255]);
        let mut p = RgbaImage::from_pixel(10, 10, white);
        // 2.5..5.5 rounds outwards to 2..6.
        paint(
            &mut p,
            &[Area {
                x: 0.25,
                y: 0.25,
                w: 0.3,
                h: 0.3,
            }],
        );
        for (x, y, c) in p.enumerate_pixels() {
            let inside = (2..6).contains(&x) && (2..6).contains(&y);
            assert_eq!(*c == Rgba([0, 0, 0, 255]), inside, "{x},{y}");
        }
    }
}
