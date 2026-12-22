//! The curves between cards, in the cards' own pixels. They are drawn from where the cards are
//! right now, so they bend along while cards move, and the dot of a finished task runs on them.

use super::shape::{HEAD, Rect};

pub type Point = (f32, f32);

/// One cubic curve: start, two handles, end.
pub type Curve = [Point; 4];

/// How the two ends of a line stand to each other.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ends {
    /// Two cards or frames side by side.
    Beside,
    /// From a frame's edge to a card inside it.
    Into,
    /// From a card to the edge of the frame it is in.
    OutOf,
}

/// The line from `a` to `b` through `lanes`. `down` is how far the picture has turned from left to
/// right (0) to top to bottom (1).
#[must_use]
pub fn curves(a: Rect, lanes: &[Rect], b: Rect, ends: Ends, down: f32) -> Vec<Curve> {
    let mix = |p: f32, q: f32| p + (q - p) * down;
    let start = |r: Rect| (mix(r.x, r.x + r.w / 2.), mix(r.y + r.h / 2., r.y));
    let end = |r: Rect| {
        (
            mix(r.x + r.w, r.x + r.w / 2.),
            mix(r.y + r.h / 2., r.y + r.h),
        )
    };
    let from = if ends == Ends::Into {
        let (x, y) = start(a);
        // Under the frame's title.
        (x, y + HEAD * down)
    } else {
        end(a)
    };
    let to = if ends == Ends::OutOf {
        end(b)
    } else {
        start(b)
    };
    let mut out = Vec::with_capacity(lanes.len() * 2 + 1);
    let mut at = from;
    for lane in lanes {
        let (i, o) = (start(*lane), end(*lane));
        out.push(bend(at, i, down));
        out.push([i, i, o, o]);
        at = o;
    }
    out.push(bend(at, to, down));
    out
}

fn bend(p: Point, q: Point, down: f32) -> Curve {
    let (x, y) = ((q.0 - p.0) / 2. * (1. - down), (q.1 - p.1) / 2. * down);
    [p, (p.0 + x, p.1 + y), (q.0 - x, q.1 - y), q]
}

/// The point at share `t` (0 to 1) of the line, each curve taking as long as it is.
#[must_use]
pub fn along(curves: &[Curve], t: f32) -> Option<Point> {
    let long = |c: &Curve| (c[3].0 - c[0].0).hypot(c[3].1 - c[0].1);
    let mut left = t.clamp(0., 1.) * curves.iter().map(long).sum::<f32>();
    for c in curves {
        let l = long(c);
        if left <= l && l > 0. {
            return Some(on(c, left / l));
        }
        left -= l;
    }
    curves.last().map(|c| c[3])
}

fn on(c: &Curve, t: f32) -> Point {
    let u = 1. - t;
    let k = [u * u * u, 3. * u * u * t, 3. * u * t * t, t * t * t];
    let sum = |f: fn(&Point) -> f32| c.iter().zip(k).map(|(p, k)| f(p) * k).sum();
    (sum(|p| p.0), sum(|p| p.1))
}

#[cfg(test)]
mod tests {
    use super::*;

    const A: Rect = Rect {
        x: 0.,
        y: 0.,
        w: 100.,
        h: 50.,
    };
    const B: Rect = Rect {
        x: 200.,
        y: 100.,
        w: 100.,
        h: 50.,
    };

    #[test]
    fn a_line_leaves_and_enters_on_the_side_the_work_runs() {
        let across = curves(A, &[], B, Ends::Beside, 0.);
        assert_eq!((across[0][0], across[0][3]), ((100., 25.), (200., 125.)));
        let down = curves(A, &[], B, Ends::Beside, 1.);
        assert_eq!((down[0][0], down[0][3]), ((50., 50.), (250., 100.)));
        // From a frame to a card inside it, and back out.
        assert_eq!(curves(A, &[], B, Ends::Into, 0.)[0][0], (0., 25.));
        assert_eq!(curves(A, &[], B, Ends::OutOf, 0.)[0][3], (300., 125.));
    }

    #[test]
    fn a_point_runs_along_the_whole_line_and_through_its_lanes() {
        let through = Rect {
            x: 120.,
            y: 300.,
            w: 60.,
            h: 14.,
        };
        let line = curves(A, &[through], B, Ends::Beside, 0.);
        assert_eq!(line.len(), 3);
        assert_eq!(along(&line, 0.), Some((100., 25.)));
        assert_eq!(along(&line, 1.), Some((200., 125.)));
        let lowest = (0_u8..=100)
            .filter_map(|i| along(&line, f32::from(i) / 100.))
            .fold(0., |m: f32, p| m.max(p.1));
        assert!((lowest - 307.).abs() < 0.5, "{lowest}");
        assert_eq!(along(&[], 0.5), None);
    }
}
