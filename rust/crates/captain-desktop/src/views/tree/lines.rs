//! The curves between cards, in the cards' own pixels. They are drawn from where the cards are
//! right now, so they bend along while cards move, and the dot of a finished task runs on them.

use super::flow::Tie;
use super::shape::{Flow, Rect};

pub type Point = (f32, f32);

/// One cubic curve: start, two handles, end.
pub type Curve = [Point; 4];

/// Where the lines from a card to those below and further in start, from its left.
const TRUNK: f32 = 20.;
/// The room a corner takes.
const CORNER: f32 = 14.;
/// Between a card and the line of a wait.
const CLEAR: f32 = 4.;

/// The line from `a` to `b`.
#[must_use]
pub fn curves(a: Rect, b: Rect, tie: Tie, flow: Flow) -> Vec<Curve> {
    match (tie, flow) {
        (Tie::Part, Flow::Across) => {
            // From the part's left side to the right one of what it belongs to.
            let (p, q) = ((a.x, a.middle().1), (b.x + b.w, b.middle().1));
            let half = (p.0 - q.0) / 2.;
            vec![[p, (p.0 - half, p.1), (q.0 + half, q.1), q]]
        }
        (Tie::Part, Flow::Down) => {
            let (y, x) = (a.middle().1, b.x + TRUNK);
            let turn = (x, y - CORNER);
            vec![
                [(a.x, y), (x, y), (x, y), turn],
                straight(turn, (x, b.y + b.h)),
            ]
        }
        (Tie::Next, _) => {
            let from = (a.middle().0, a.y + a.h + CLEAR);
            vec![straight(from, (b.middle().0, b.y - CLEAR))]
        }
        (Tie::Around(out), _) => {
            // Out below the middle and in above it, clear of the lines to the card's own parts.
            let way = if b.y < a.y { -1. } else { 1. };
            let start = (a.x + a.w + CLEAR, a.middle().1 + way * a.h / 4.);
            let end = (b.x + b.w + CLEAR, b.middle().1 - way * b.h / 4.);
            let x = start.0.max(end.0) + out - CLEAR;
            let (down, up) = ((x, start.1 + way * CORNER), (x, end.1 - way * CORNER));
            vec![
                [start, (x, start.1), (x, start.1), down],
                straight(down, up),
                [up, (x, end.1), (x, end.1), end],
            ]
        }
    }
}

fn straight(p: Point, q: Point) -> Curve {
    [p, p, q, q]
}

/// The two sides of an arrow's head at the end of `run`, each `size` long; its tip between them.
#[must_use]
pub fn head(run: &[Curve], size: f32) -> Option<[Point; 3]> {
    let [_, _, near, tip] = *run.last()?;
    let from = if near == tip { run.last()?[0] } else { near };
    let (dx, dy) = (tip.0 - from.0, tip.1 - from.1);
    let long = dx.hypot(dy);
    if long <= 0. {
        return None;
    }
    let (x, y) = (dx / long * size, dy / long * size);
    let edge = |s: f32| (tip.0 - x - y * s, tip.1 - y + x * s);
    Some([edge(0.6), tip, edge(-0.6)])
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
        x: 200.,
        y: 0.,
        w: 100.,
        h: 40.,
    };

    fn below(y: f32) -> Rect {
        Rect { y, ..A }
    }

    #[test]
    fn a_part_ties_to_the_side_of_its_task_or_to_the_task_above() {
        let task = Rect {
            x: 0.,
            y: 100.,
            ..A
        };
        let line = curves(A, task, Tie::Part, Flow::Across);
        assert_eq!((line[0][0], line[0][3]), ((200., 20.), (100., 120.)));
        let above = Rect { x: 180., ..A };
        let line = curves(below(80.), above, Tie::Part, Flow::Down);
        assert_eq!(line[0][0], (200., 100.));
        assert_eq!(line[1][3], (200., 40.));
    }

    #[test]
    fn a_wait_runs_down_to_the_next_card_or_beside_those_between() {
        let next = curves(A, below(80.), Tie::Next, Flow::Across);
        assert_eq!((next[0][0], next[0][3]), ((250., 44.), (250., 76.)));
        let [l, tip, r] = head(&next, 10.).unwrap();
        assert!(l.1 < tip.1 && r.1 < tip.1 && (l.0 - 250.).signum() != (r.0 - 250.).signum());
        let past = curves(A, below(160.), Tie::Around(20.), Flow::Across);
        let most = past.iter().flatten().fold(0., |m: f32, p| m.max(p.0));
        assert!((most - 320.).abs() < 0.01);
        assert_eq!(past[2][3], (304., 170.));
        // Its head points back at the card.
        assert!(head(&past, 10.).unwrap()[0].0 > 304.);
        assert_eq!(head(&[], 10.), None);
    }

    #[test]
    fn a_point_runs_along_the_whole_line() {
        let line = curves(A, below(160.), Tie::Around(20.), Flow::Across);
        assert_eq!(along(&line, 0.), Some(line[0][0]));
        assert_eq!(along(&line, 1.), Some(line[2][3]));
        assert!(along(&line, 0.5).is_some_and(|p| (p.0 - 320.).abs() < 0.01));
        assert_eq!(along(&[], 0.5), None);
    }
}
