//! Where a picture larger or smaller than its window stands in it, and how large it is.

/// Width and height, or left and top, in px.
pub type Pair = (f32, f32);

const SMALLEST: f32 = 0.1;
const LARGEST: f32 = 6.;
/// Fitted, a small drawing does not grow past this.
const FITTED: f32 = 1.5;
/// A picture whose whole is smaller than this, beside what fills one side of the window, is long.
const STRIP: f32 = 0.4;
/// Left free around a fitted picture.
const MARGIN: f32 = 16.;
/// So much of the picture stays in sight, however far it is dragged.
const KEPT: f32 = 48.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Place {
    pub scale: f32,
    pub at: Pair,
}

/// Fitted into its window until the person zooms or drags.
#[derive(Clone, Copy, Debug, Default)]
pub struct Zoom {
    place: Option<Place>,
    /// Made of pixels, which blur when they grow.
    pixels: bool,
}

impl Zoom {
    /// For a picture that is a file, not drawn here.
    #[must_use]
    pub const fn of_pixels() -> Self {
        Self {
            place: None,
            pixels: true,
        }
    }

    #[must_use]
    pub fn place(self, window: Pair, picture: Pair) -> Place {
        self.place.map_or_else(
            || fitted(window, picture, self.pixels),
            |p| Place {
                at: kept(p, window, picture),
                ..p
            },
        )
    }

    /// Larger or smaller by `factor`; what is under `around` stays there.
    pub fn by(&mut self, factor: f32, around: Pair, window: Pair, picture: Pair) {
        let was = self.place(window, picture);
        // A picture fitted smaller than the limit does not jump up to it.
        let scale = (was.scale * factor).clamp(SMALLEST.min(was.scale), LARGEST);
        let k = scale / was.scale;
        let to = |at: f32, around: f32| around - (around - at) * k;
        self.place = Some(Place {
            scale,
            at: (to(was.at.0, around.0), to(was.at.1, around.1)),
        });
    }

    pub fn drag(&mut self, by: Pair, window: Pair, picture: Pair) {
        let was = self.place(window, picture);
        let mut to = Place {
            at: (was.at.0 + by.0, was.at.1 + by.1),
            ..was
        };
        to.at = kept(to, window, picture);
        self.place = Some(to);
    }

    pub fn fit(&mut self) {
        self.place = None;
    }
}

/// Whole and in the middle. A long picture of pixels would be a strip nobody can read: it fills the
/// window's other side and stands at its beginning.
fn fitted(window: Pair, picture: Pair, pixels: bool) -> Place {
    let most = if pixels { 1. } else { FITTED };
    let one = |w: f32, p: f32| ((w - 2. * MARGIN).max(1.) / p.max(1.)).min(most);
    let (across, down) = (one(window.0, picture.0), one(window.1, picture.1));
    let (whole, filled) = (across.min(down), across.max(down));
    if pixels && whole < filled * STRIP {
        let start = |w: f32, p: f32| ((w - p * filled) / 2.).max(MARGIN);
        return Place {
            scale: filled,
            at: (start(window.0, picture.0), start(window.1, picture.1)),
        };
    }
    let mid = |w: f32, p: f32| (w - p * whole) / 2.;
    Place {
        scale: whole,
        at: (mid(window.0, picture.0), mid(window.1, picture.1)),
    }
}

fn kept(p: Place, window: Pair, picture: Pair) -> Pair {
    let one = |at: f32, w: f32, pic: f32| {
        let size = pic * p.scale;
        let keep = KEPT.min(size).min(w);
        at.min(w - keep).max(keep - size)
    };
    (
        one(p.at.0, window.0, picture.0),
        one(p.at.1, window.1, picture.1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Pair = (432., 332.);

    fn near(a: Pair, b: Pair) -> bool {
        (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01
    }

    #[test]
    fn a_large_picture_fits_whole_and_a_small_one_grows_a_little() {
        let p = Zoom::default().place(WINDOW, (800., 300.));
        assert!((p.scale - 0.5).abs() < 0.001 && near(p.at, (16., 91.)));
        let p = Zoom::default().place(WINDOW, (100., 100.));
        assert!((p.scale - FITTED).abs() < 0.001 && near(p.at, (141., 91.)));
        let p = Zoom::of_pixels().place(WINDOW, (100., 100.));
        assert!((p.scale - 1.).abs() < 0.001 && near(p.at, (166., 116.)));
    }

    #[test]
    fn a_long_picture_of_pixels_starts_at_its_beginning_and_fills_the_other_side() {
        let p = Zoom::of_pixels().place(WINDOW, (800., 6000.));
        assert!((p.scale - 0.5).abs() < 0.001 && near(p.at, (16., 16.)));
        let p = Zoom::of_pixels().place(WINDOW, (6000., 600.));
        assert!((p.scale - 0.5).abs() < 0.001 && near(p.at, (16., 16.)));
        // Narrow: at its own size, in the middle across.
        let p = Zoom::of_pixels().place(WINDOW, (100., 6000.));
        assert!((p.scale - 1.).abs() < 0.001 && near(p.at, (166., 16.)));
        // Dragged on from there, it does not jump.
        let mut z = Zoom::of_pixels();
        z.drag((0., -40.), WINDOW, (800., 6000.));
        assert!(near(z.place(WINDOW, (800., 6000.)).at, (16., -24.)));
        // A drawing is seen whole.
        let p = Zoom::default().place(WINDOW, (800., 6000.));
        assert!((p.scale - 0.05).abs() < 0.001);
    }

    #[test]
    fn what_is_under_the_pointer_stays_there() {
        let (pic, around) = ((800., 300.), (100., 120.));
        let mut z = Zoom::default();
        let under = |z: Zoom| {
            let p = z.place(WINDOW, pic);
            ((around.0 - p.at.0) / p.scale, (around.1 - p.at.1) / p.scale)
        };
        let before = under(z);
        z.by(3., around, WINDOW, pic);
        assert!((z.place(WINDOW, pic).scale - 1.5).abs() < 0.001);
        assert!(near(before, under(z)));
        z.by(1000., around, WINDOW, pic);
        assert!((z.place(WINDOW, pic).scale - LARGEST).abs() < 0.001);
        z.fit();
        assert!(near(z.place(WINDOW, pic).at, (16., 91.)));
    }

    #[test]
    fn a_picture_cannot_be_dragged_or_resized_out_of_sight() {
        let pic = (800., 300.);
        let mut z = Zoom::default();
        z.drag((5000., -5000.), WINDOW, pic);
        assert!(near(z.place(WINDOW, pic).at, (432. - KEPT, KEPT - 150.)));
        z.drag((-10., 10.), WINDOW, pic);
        assert!(near(z.place(WINDOW, pic).at, (374., KEPT - 140.)));
        // A narrower window.
        assert!(near(z.place((300., 332.), pic).at, (252., KEPT - 140.)));
    }

    #[test]
    fn a_picture_fitted_very_small_does_not_jump() {
        let pic = (10_000., 10_000.);
        let mut z = Zoom::default();
        let was = z.place(WINDOW, pic).scale;
        z.by(0.5, (0., 0.), WINDOW, pic);
        assert!((z.place(WINDOW, pic).scale - was).abs() < 0.0001);
        z.by(1.1, (0., 0.), WINDOW, pic);
        assert!((z.place(WINDOW, pic).scale - was * 1.1).abs() < 0.0001);
    }
}
