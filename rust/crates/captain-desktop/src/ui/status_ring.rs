//! The mark of a state: a dot before its turn comes, a ring that turns while something is being done, a tick when it is done,
//! a person when it waits for the person, a red cross when it failed. They are few, so that
//! each can be told at a glance, and none relies on its colour; words beside it say the rest. Only work going on moves, and without redrawing the window ([`super::motion`]).

use std::time::Duration;

use gpui_kit::prelude::*;
use gpui_kit::{
    App, ElementId, IntoElement, Pixels, RenderOnce, TimedTransformation, Transformation, Window,
    px, rems, size, svg,
};

use super::motion;
use super::tone::Tone;

const TICK: Duration = Duration::from_millis(350);
const TURN: Duration = Duration::from_secs(1);
/// 14 px at normal text size.
const WIDE: f32 = 0.875;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ring {
    /// Nothing goes on, though it has begun or could: an empty ring.
    Todo,
    /// Its turn has not come: a small dot, so that the eye finds what moves or asks first (Luke
    /// picked it 12/25 over the empty ring).
    Later,
    /// Work goes on, of whatever kind: an arc that turns.
    Running,
    /// Waits for the person: a disc with a person in it.
    NeedsYou,
    Done,
    Failed,
    /// Paused by the person: two bars.
    Paused,
    Cancelled,
    /// One of several ways to do it: a diamond.
    Option,
    Archived,
}

/// `$body` on a 16 × 16 canvas; only its opacity counts, GPUI fills in the colour.
macro_rules! shape {
    ($body:literal) => {
        concat!(
            r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16" fill="none" stroke="#000" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">"##,
            $body,
            "</svg>"
        )
        .as_bytes()
    };
}

impl Ring {
    fn shape(self) -> &'static [u8] {
        match self {
            Self::Todo => shape!(r#"<circle cx="8" cy="8" r="6.5"/>"#),
            Self::Later => {
                shape!(r##"<circle fill="#000" stroke="none" cx="8" cy="8" r="2.6"/>"##)
            }
            Self::Running => shape!(
                r#"<circle cx="8" cy="8" r="6.5" stroke-opacity=".28"/><path d="M8 1.5A6.5 6.5 0 0 1 14.5 8"/>"#
            ),
            Self::NeedsYou => shape!(
                r##"<path fill="#000" stroke="none" fill-rule="evenodd" d="M8 .5a7.5 7.5 0 1 0 0 15 7.5 7.5 0 0 0 0-15zM8 3.4a2.3 2.3 0 1 0 0 4.6 2.3 2.3 0 0 0 0-4.6zM3.9 11.9h8.2c-.4-1.9-2-3-4.1-3s-3.7 1.1-4.1 3z"/>"##
            ),
            Self::Done => shape!(r#"<path d="M2.8 8.6l3.4 3.5 7-8"/>"#),
            Self::Failed => shape!(r#"<path d="M3.5 3.5l9 9M12.5 3.5l-9 9"/>"#),
            Self::Paused => {
                shape!(
                    r##"<path fill="#000" stroke="none" d="M3.6 2.5h3v11h-3zM9.4 2.5h3v11h-3z"/>"##
                )
            }
            Self::Cancelled => {
                shape!(r#"<circle cx="8" cy="8" r="6.5"/><path d="M3.6 12.4l8.8-8.8"/>"#)
            }
            Self::Option => shape!(r#"<path d="M8 1.8L14.2 8 8 14.2 1.8 8z"/>"#),
            Self::Archived => shape!(
                r#"<rect x="1.8" y="2.5" width="12.4" height="11" rx="1.5"/><path d="M2 6.5h12"/>"#
            ),
        }
    }

    fn tone(self) -> Tone {
        match self {
            Self::NeedsYou => Tone::Waiting,
            Self::Done => Tone::Success,
            Self::Failed => Tone::Failed,
            Self::Running => Tone::Running,
            _ => Tone::Muted,
        }
    }

    /// How long one turn takes; None for the states that keep still.
    fn turn(self) -> Option<Duration> {
        (self == Self::Running).then_some(TURN)
    }
}

/// One mark, as wide as a 14 px letter is at normal text size unless told otherwise, growing with the text. `id` is one mark's own: a tick bounces once when
/// the mark with this id becomes done on screen, not each time a page opens.
#[derive(Debug, IntoElement)]
pub struct StatusRing {
    id: ElementId,
    ring: Ring,
    size: Option<Pixels>,
}

impl StatusRing {
    pub fn new(id: impl Into<ElementId>, ring: Ring) -> Self {
        Self {
            id: id.into(),
            ring,
            size: None,
        }
    }

    /// This wide whatever the text size.
    #[must_use]
    pub fn size(mut self, size: Pixels) -> Self {
        self.size = Some(size);
        self
    }
}

/// Rounded to an even number of pixels: GPUI keeps a picture of every size it ever drew, and a
/// zoom goes through hundreds.
fn even(size: Pixels) -> Pixels {
    px((f32::from(size) / 2.).round().max(1.) * 2.)
}

impl RenderOnce for StatusRing {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let done = self.ring == Ring::Done;
        let new = motion::once(self.id, done, TICK, window, cx);
        let size_now = self
            .size
            .unwrap_or_else(|| rems(WIDE).to_pixels(window.rem_size()));
        svg()
            .flex_none()
            .size(even(size_now))
            .data(self.ring.shape())
            .text_color(self.ring.tone().hsla(cx))
            .when(done && new < 1., |s| {
                let k = bounce(new);
                s.with_transformation(Transformation::scale(size(k, k)))
            })
            .when_some(self.ring.turn(), |s, turn| {
                s.with_timed_transformation(
                    TimedTransformation::rotation(turn, Transformation::default())
                        .with_max_fps(motion::FPS),
                )
            })
    }
}

/// From small past its size and back, as `t` goes from 0 to 1.
fn bounce(t: f32) -> f32 {
    if t < 0.6 {
        0.2 + (1.25 - 0.2) * t / 0.6
    } else {
        1.25 - 0.25 * (t - 0.6) / 0.4
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_work_going_on_moves_and_is_blue() {
        for r in [
            Ring::Todo,
            Ring::Later,
            Ring::Running,
            Ring::NeedsYou,
            Ring::Done,
            Ring::Failed,
            Ring::Paused,
            Ring::Cancelled,
            Ring::Option,
            Ring::Archived,
        ] {
            assert_eq!(r.turn().is_some(), r.tone() == Tone::Running, "{r:?}");
        }
    }

    #[test]
    fn waiting_for_the_person_does_not_look_like_a_failure() {
        assert_eq!(Ring::NeedsYou.tone(), Tone::Waiting);
        assert_eq!(Ring::Failed.tone(), Tone::Failed);
        assert_ne!(Ring::NeedsYou.shape(), Ring::Failed.shape());
    }

    #[test]
    fn a_tick_ends_at_its_own_size() {
        assert!((bounce(1.) - 1.).abs() < 1e-6);
        assert!(bounce(0.6) > 1.2);
    }
}
