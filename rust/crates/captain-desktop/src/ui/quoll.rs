//! Quoll's face while Quoll thinks: it looks from side to side and blinks now and then (Luke 12/25,
//! instead of the words 在想…). The drawing is `views/captain/avatar.svg` taken apart, one
//! single-colour SVG per layer, because only those move without redrawing ([`super::motion`]):
//! change both together.

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Easing, Hsla, Pixels, TimedTransformation, Transformation, div, point, px, rgb, svg,
};

use super::motion;

/// `$body` on the avatar's canvas; only its opacity counts, GPUI fills in the colour.
macro_rules! layer {
    ($body:literal) => {
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 96 96">"#,
            $body,
            "</svg>"
        )
        .as_bytes()
    };
}

/// The canvas's width, the unit of every distance below.
const CANVAS: f32 = 96.;
/// From one side to the other and back.
const LOOK: Duration = Duration::from_millis(3600);
/// How far the head goes to each side. Its ears stay inside the circle.
const HEAD: f32 = 2.5;
/// How far the pupils go: ahead of the head, still inside the eyes.
const PUPILS: f32 = 6.;

const PURPLE: u32 = 0x00A9_9BFF;
const FUR: u32 = 0x002E_2A3A;
const PINK: u32 = 0x00F7_9AA8;
const WHITE: u32 = 0x00FF_FFFF;
const PUPIL: u32 = 0x0017_141C;
const EDGE: u32 = 0x00FF_F3E3;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Moves {
    No,
    /// To each side by this much.
    Side(f32),
    /// With the head, and shut for a moment.
    Lids,
}

/// From the back to the front.
const LAYERS: [(u32, Moves, &[u8]); 10] = [
    (
        FUR,
        Moves::Side(HEAD),
        layer!(r#"<circle cx="24" cy="36" r="15"/><circle cx="72" cy="36" r="15"/>"#),
    ),
    (
        PINK,
        Moves::Side(HEAD),
        layer!(r#"<circle cx="24" cy="37" r="8.5"/><circle cx="72" cy="37" r="8.5"/>"#),
    ),
    (
        FUR,
        Moves::Side(HEAD),
        layer!(
            r#"<path d="M48 27C68 27 83 41 83 60C83 72 74 80 66 86H30C22 80 13 72 13 60C13 41 28 27 48 27Z"/>"#
        ),
    ),
    (
        WHITE,
        Moves::Side(HEAD),
        layer!(
            r#"<circle cx="48" cy="36" r="3.6"/><circle cx="36" cy="40" r="2.8"/><circle cx="60" cy="40" r="2.8"/><circle cx="33" cy="57" r="9.5"/><circle cx="63" cy="57" r="9.5"/>"#
        ),
    ),
    (
        PUPIL,
        Moves::Side(PUPILS),
        layer!(r#"<circle cx="33" cy="56" r="5.8"/><circle cx="63" cy="56" r="5.8"/>"#),
    ),
    (
        WHITE,
        Moves::Side(PUPILS),
        layer!(r#"<circle cx="35" cy="54" r="1.9"/><circle cx="65" cy="54" r="1.9"/>"#),
    ),
    (
        FUR,
        Moves::Lids,
        layer!(r#"<circle cx="33" cy="57" r="10.2"/><circle cx="63" cy="57" r="10.2"/>"#),
    ),
    (
        PINK,
        Moves::Side(HEAD),
        layer!(r#"<ellipse cx="48" cy="70" rx="6.5" ry="5"/>"#),
    ),
    // Cut to the avatar's circle here: GPUI cuts children to a box, not to round corners.
    (
        EDGE,
        Moves::No,
        layer!(r#"<path d="M10.53 78A48 48 0 0 0 85.47 78Z"/>"#),
    ),
    (
        PINK,
        Moves::No,
        layer!(
            r#"<rect x="19" y="71" width="14" height="13" rx="6.5"/><rect x="63" y="71" width="14" height="13" rx="6.5"/>"#
        ),
    ),
];

impl Moves {
    /// In a face `wide` pixels across.
    fn way(self, wide: f32) -> Option<TimedTransformation> {
        let at = |x: f32| Transformation::translate(point(px(x * wide / CANVAS), px(0.)));
        let look = |by: f32, from: f32, to: f32| {
            TimedTransformation::new(LOOK)
                .from(at(-by).with_alpha(from))
                .to(at(by).with_alpha(to))
                .with_easing(Easing::EaseInOut)
                .alternate()
                .with_max_fps(motion::FPS)
        };
        match self {
            Self::No => None,
            Self::Side(by) => Some(look(by, 1., 1.)),
            Self::Lids => Some(look(HEAD, 0., 1.).with_alpha_easing(Easing::Heartbeat)),
        }
    }
}

/// The face, `size` wide, on its round ground.
#[must_use]
pub fn thinking(size: Pixels) -> AnyElement {
    let layers = LAYERS.map(|(color, moves, shape)| {
        let picture = svg()
            .absolute()
            .top_0()
            .left_0()
            .size(size)
            .data(shape)
            .text_color(Hsla::from(rgb(color)));
        match moves.way(size.into()) {
            Some(way) => picture.with_timed_transformation(way),
            None => picture,
        }
    });
    div()
        .relative()
        .flex_none()
        .size(size)
        .rounded_full()
        .bg(rgb(PURPLE))
        .children(layers)
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_face_is_the_avatars() {
        let avatar = include_str!("../views/captain/avatar.svg");
        for color in [PURPLE, FUR, PINK, PUPIL, EDGE] {
            assert!(avatar.contains(&format!("#{color:06X}")), "{color:06X}");
        }
        for shape in [
            "M48 27C68 27 83 41 83 60C83 72 74 80 66 86H30C22 80 13 72 13 60C13 41 28 27 48 27Z",
            r#"cx="48" cy="70" rx="6.5" ry="5""#,
        ] {
            assert!(avatar.contains(shape), "{shape}");
            let ours = |l: &(u32, Moves, &[u8])| String::from_utf8_lossy(l.2).contains(shape);
            assert!(LAYERS.iter().any(ours), "{shape}");
        }
    }
}
