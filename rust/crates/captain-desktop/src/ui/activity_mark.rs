//! The moving mark of what an agent does right now, at the left of a main task (Luke 12/24). Each
//! is a few single-colour SVGs of which some go to and fro, so nothing is redrawn
//! ([`super::motion`]).

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, Easing, IntoElement, Pixels, RenderOnce, TimedTransformation, Transformation, Window, div,
    point, px, radians, size, svg,
};

use super::activity::Activity;
use super::motion;
use super::tone::Tone;

/// `$body` on a 24 × 24 canvas; only its opacity counts, GPUI fills in the colour.
macro_rules! part {
    ($body:literal) => {
        concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 24 24" fill="none" stroke="#000" stroke-width="2.1" stroke-linecap="round" stroke-linejoin="round">"##,
            $body,
            "</svg>"
        )
        .as_bytes()
    };
}

/// How a part looks at one end of its way, in 24ths of the mark.
#[derive(Clone, Copy)]
struct Pose {
    x: f32,
    y: f32,
    turn: f32,
    scale: f32,
    alpha: f32,
}

const REST: Pose = Pose {
    x: 0.,
    y: 0.,
    turn: 0.,
    scale: 1.,
    alpha: 1.,
};

const fn moved(x: f32, y: f32) -> Pose {
    Pose { x, y, ..REST }
}

const fn turned(turn: f32) -> Pose {
    Pose { turn, ..REST }
}

impl Pose {
    fn at(self, wide: f32) -> Transformation {
        Transformation::scale(size(self.scale, self.scale))
            .with_translation(point(px(self.x * wide / 24.), px(self.y * wide / 24.)))
            .with_rotation(radians(self.turn.to_radians()))
            .with_alpha(self.alpha)
    }
}

struct Part {
    shape: &'static [u8],
    /// From where to where, and how many milliseconds one way takes.
    way: Option<(Pose, Pose, u64)>,
    /// Back to its start in one jump, not the way it came.
    again: bool,
}

const fn still(shape: &'static [u8]) -> Part {
    Part {
        shape,
        way: None,
        again: false,
    }
}

const fn sways(shape: &'static [u8], from: Pose, to: Pose, ms: u64) -> Part {
    Part {
        shape,
        way: Some((from, to, ms)),
        again: false,
    }
}

impl Activity {
    fn parts(self) -> Vec<Part> {
        match self {
            Self::Planning => vec![
                still(part!(
                    r#"<path d="M19 7.5V5a2 2 0 0 0-2-2H5a2 2 0 0 0-2 2v14a2 2 0 0 0 2 2h3M7.5 8h7M7.5 12.5h3"/>"#
                )),
                sways(
                    part!(
                        r##"<path fill="#000" stroke="none" d="M19.2 9.8a2.05 2.05 0 0 1 2.9 2.9L14.6 20.2l-4.1 1.2 1.2-4.1z"/>"##
                    ),
                    moved(-1.6, 1.2),
                    moved(1.4, -1.2),
                    400,
                ),
            ],
            Self::Coding => vec![
                sways(
                    part!(r#"<path stroke-width="2.4" d="M7 6.5L1.8 12 7 17.5"/>"#),
                    moved(1.6, 0.),
                    REST,
                    800,
                ),
                sways(
                    part!(r#"<path stroke-width="2.4" d="M17 6.5L22.2 12 17 17.5"/>"#),
                    moved(-1.6, 0.),
                    REST,
                    800,
                ),
                still(part!(r#"<path d="M13.9 5L10.1 19"/>"#)),
            ],
            Self::Testing => vec![
                sways(
                    part!(
                        r##"<path d="M8.5 2.5h7M10 2.5v6L4 18.5A2 2 0 0 0 5.8 21.5h12.4A2 2 0 0 0 20 18.5L14 8.5v-6"/><path fill="#000" stroke="none" d="M7.8 14.5h8.4l2.8 4.6a1.1 1.1 0 0 1-1 1.6H6a1.1 1.1 0 0 1-1-1.6z"/>"##
                    ),
                    turned(-9.),
                    turned(9.),
                    800,
                ),
                Part {
                    shape: part!(
                        r##"<circle cx="12" cy="12" r="1.7" fill="#000" stroke="none"/>"##
                    ),
                    way: Some((
                        moved(0., 2.),
                        Pose {
                            alpha: 0.,
                            ..moved(0., -7.)
                        },
                        800,
                    )),
                    again: true,
                },
            ],
            Self::Debugging => vec![
                sways(
                    part!(
                        r#"<path stroke-width="1.9" d="M7 11.5L2.8 9M7 15H2.2M7.5 18l-3.8 3M17 11.5L21.2 9M17 15h4.8M16.5 18l3.8 3M9.2 5L7.5 2.2M14.8 5l1.7-2.8"/>"#
                    ),
                    turned(-7.),
                    turned(7.),
                    400,
                ),
                sways(
                    part!(
                        r##"<path fill="#000" stroke="none" d="M12 3.5a4.3 4.3 0 0 1 4.3 3.9H7.7A4.3 4.3 0 0 1 12 3.5zM6.8 9h4.4v13.2C8.7 21.8 6.8 19.5 6.8 16.5zM12.8 9h4.4v7.5c0 3-1.9 5.3-4.4 5.7z"/>"##
                    ),
                    turned(4.),
                    turned(-4.),
                    800,
                ),
            ],
            Self::Checking => vec![
                still(part!(
                    r##"<path d="M8.5 4H6a2 2 0 0 0-2 2v13.5a2 2 0 0 0 2 2h12a2 2 0 0 0 2-2V6a2 2 0 0 0-2-2h-2.5"/><rect x="8" y="1.8" width="8" height="4.6" rx="1.4" fill="#000" stroke="none"/>"##
                )),
                sways(
                    part!(r#"<path stroke-width="2.4" d="M8.3 14l2.7 2.7L16 11.2"/>"#),
                    Pose {
                        scale: 0.85,
                        alpha: 0.3,
                        ..REST
                    },
                    REST,
                    800,
                ),
            ],
            Self::Reading => vec![sways(
                part!(
                    r#"<path stroke-width="2.3" d="M15.6 15.6L20.5 20.5M17.5 10.5a7 7 0 1 1-14 0 7 7 0 0 1 14 0z"/>"#
                ),
                moved(-1.2, -0.8),
                moved(1.6, 1.2),
                800,
            )],
        }
    }
}

#[derive(Debug, IntoElement)]
pub struct ActivityMark {
    activity: Activity,
    size: Pixels,
}

impl ActivityMark {
    #[must_use]
    pub const fn new(activity: Activity, size: Pixels) -> Self {
        Self { activity, size }
    }
}

impl RenderOnce for ActivityMark {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        let wide = f32::from(self.size);
        let color = Tone::Running.hsla(cx);
        let parts = self.activity.parts().into_iter().map(|p| {
            let picture = svg()
                .absolute()
                .top_0()
                .left_0()
                .size(self.size)
                .data(p.shape)
                .text_color(color);
            let Some((from, to, ms)) = p.way else {
                return picture;
            };
            let way = TimedTransformation::new(Duration::from_millis(ms))
                .from(from.at(wide))
                .to(to.at(wide))
                .with_max_fps(motion::FPS);
            picture.with_timed_transformation(if p.again {
                way
            } else {
                way.with_easing(Easing::EaseInOut).alternate()
            })
        });
        div().relative().flex_none().size(self.size).children(parts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_activity_moves_and_has_a_picture_of_its_own() {
        let all = [
            Activity::Coding,
            Activity::Testing,
            Activity::Debugging,
            Activity::Checking,
            Activity::Planning,
            Activity::Reading,
        ];
        for (i, a) in all.iter().enumerate() {
            assert!(a.parts().iter().any(|p| p.way.is_some()), "{a:?}");
            for b in &all[i + 1..] {
                assert_ne!(a.parts()[0].shape, b.parts()[0].shape, "{a:?} {b:?}");
            }
        }
    }
}
