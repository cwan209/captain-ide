//! The bar of parts bent to a ring, for a card without room for a bar: one part per subtask from
//! the top on, clockwise.

use std::f32::consts::{PI, TAU};

use gpui_kit::prelude::*;
use gpui_kit::{
    App, ElementId, Hsla, IntoElement, PathBuilder, Pixels, RenderOnce, Window, canvas, point, px,
};

use super::{Segment, together};
use crate::ui::motion;
use crate::ui::tone::Tone;

/// Its line and the gap between two parts, as shares of the ring's width.
const LINE: f32 = 0.12;
const GAP: f32 = 0.09;

/// A ring of equal parts, `size` wide and high.
pub fn ring(
    id: impl Into<ElementId>,
    parts: impl IntoIterator<Item = Segment>,
    size: Pixels,
) -> Ring {
    Ring {
        id: id.into(),
        parts: together(parts.into_iter().collect()),
        size,
    }
}

#[derive(Debug, IntoElement)]
pub struct Ring {
    id: ElementId,
    parts: Vec<Segment>,
    size: Pixels,
}

impl RenderOnce for Ring {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let track = Tone::Text.hsla(cx).opacity(0.16);
        let weights: Vec<f32> = self.parts.iter().map(|p| p.weight).collect();
        let mut arcs: Vec<(f32, f32, Hsla)> = Vec::new();
        for ((i, part), (from, to)) in (0_u64..).zip(&self.parts).zip(spans(&weights)) {
            let at = ElementId::NamedChild(self.id.clone().into(), i.to_string().into());
            let filled = motion::fill(at, part.filled, window, cx);
            arcs.push((from, to, track));
            if filled > 0. {
                arcs.push((from, from + (to - from) * filled, part.tone.hsla(cx)));
            }
        }
        canvas(
            |_, _, _| {},
            move |b, (), window, _| {
                let wide = f32::from(b.size.width);
                let line = wide * LINE;
                let radius = (wide - line) / 2.;
                let middle = b.center();
                let at = |(x, y): (f32, f32)| middle + point(px(x * radius), px(y * radius));
                for (from, to, colour) in &arcs {
                    let mut path = PathBuilder::stroke(px(line));
                    path.move_to(at(on(*from)));
                    for [a, b, end] in bends(*from, *to) {
                        path.cubic_bezier_to(at(end), at(a), at(b));
                    }
                    if let Ok(path) = path.build() {
                        window.paint_path(path, *colour);
                    }
                }
            },
        )
        .flex_none()
        .size(self.size)
    }
}

/// Where each part begins and ends, in radians from the top. One part alone is the whole ring;
/// the gaps of many never take more than a third of it.
fn spans(weights: &[f32]) -> Vec<(f32, f32)> {
    let sum: f32 = weights.iter().sum();
    let mut at = 0.;
    (weights.iter())
        .map(|w| {
            let long = TAU * w / sum;
            let gap = if weights.len() > 1 {
                (GAP * 2.).min(long / 3.)
            } else {
                0.
            };
            let span = (at + gap / 2., at + long - gap / 2.);
            at += long;
            span
        })
        .collect()
}

/// The point at `angle` on a circle of radius 1.
fn on(angle: f32) -> (f32, f32) {
    (angle.sin(), -angle.cos())
}

/// The arc between two angles as curves of a quarter at most: two handles and an end each.
fn bends(from: f32, to: f32) -> Vec<[(f32, f32); 3]> {
    let count = [1_u8, 2, 3]
        .into_iter()
        .find(|n| to - from <= f32::from(*n) * PI / 2.)
        .unwrap_or(4);
    let step = (to - from) / f32::from(count);
    let reach = 4. / 3. * (step / 4.).tan();
    (0..count)
        .map(|i| {
            let (a, b) = (from + step * f32::from(i), from + step * f32::from(i + 1));
            let ((ax, ay), (bx, by)) = (on(a), on(b));
            // Along the circle at a is (cos a, sin a).
            [
                (ax - ay * reach, ay + ax * reach),
                (bx + by * reach, by - bx * reach),
                (bx, by),
            ]
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_share_the_ring_with_a_gap_between_them() {
        assert_eq!(spans(&[1.]), [(0., TAU)]);
        let five = spans(&[1.; 5]);
        assert!(five.windows(2).all(|w| w[0].1 < w[1].0));
        assert!(five[0].0 > 0. && five[4].1 < TAU);
        let many = spans(&[1.; 40]);
        assert!(many.iter().all(|(a, b)| b - a > TAU / 40. * 0.6));
    }

    #[test]
    fn the_curves_stay_on_the_circle() {
        assert_eq!(bends(0., TAU).len(), 4);
        for (from, to) in [(0., TAU), (0.3, 1.1), (2., 4.5)] {
            let mut p = on(from);
            for [a, b, end] in bends(from, to) {
                let mid = |p: f32, a: f32, b: f32, e: f32| (p + 3. * a + 3. * b + e) / 8.;
                let (x, y) = (mid(p.0, a.0, b.0, end.0), mid(p.1, a.1, b.1, end.1));
                assert!((x.hypot(y) - 1.).abs() < 0.001);
                p = end;
            }
        }
    }
}
