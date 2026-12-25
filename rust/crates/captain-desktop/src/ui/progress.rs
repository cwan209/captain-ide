//! Progress bars: one part per subtask ([`segments`]) or one plain bar ([`meter`]). A part eases
//! to its new length and takes the colour of its state, so a tree's bar reads at a glance.

use gpui_kit::component::h_flex;
use gpui_kit::prelude::*;
use gpui_kit::{App, ElementId, IntoElement, Pixels, RenderOnce, Window, div, px, relative};

mod ring;

pub use ring::ring;

use super::motion;
use super::tone::Tone;

/// More parts than this are too thin to see in a sidebar: they are put together by colour.
const MOST: usize = 40;

/// One part of a bar: how far it is filled (0 to 1) and in which colour.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    pub tone: Tone,
    pub filled: f32,
    /// Its share of the bar's length; 1 for all but parts put together.
    weight: f32,
}

impl Segment {
    #[must_use]
    pub const fn new(tone: Tone, filled: f32) -> Self {
        Self {
            tone,
            filled,
            weight: 1.,
        }
    }
}

/// A bar of equal parts, `height` high and as wide as its parent.
pub fn segments(
    id: impl Into<ElementId>,
    parts: impl IntoIterator<Item = Segment>,
    height: Pixels,
) -> Segments {
    Segments {
        id: id.into(),
        parts: together(parts.into_iter().collect()),
        height,
    }
}

/// One plain bar, 4 px high and as wide as its parent.
pub fn meter(id: impl Into<ElementId>, tone: Tone, filled: f32) -> Segments {
    segments(id, [Segment::new(tone, filled)], px(4.))
}

#[derive(Debug, IntoElement)]
pub struct Segments {
    id: ElementId,
    parts: Vec<Segment>,
    height: Pixels,
}

impl RenderOnce for Segments {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let (height, round) = (self.height, self.height / 2.);
        let track = Tone::Text.hsla(cx).opacity(0.16);
        let gap = if self.parts.len() > 16 { 1. } else { 4. };
        let id = self.id;
        let parts: Vec<_> = (0_u64..)
            .zip(self.parts)
            .map(|(i, part)| {
                let at = ElementId::NamedChild(id.clone().into(), i.to_string().into());
                let filled = motion::fill(at, part.filled, window, cx);
                div()
                    .h_full()
                    .flex_basis(px(0.))
                    .flex_grow(part.weight)
                    .min_w(px(1.))
                    .rounded(round)
                    .overflow_hidden()
                    .bg(track)
                    .child(
                        div()
                            .h_full()
                            .w(relative(filled))
                            .rounded(round)
                            .bg(part.tone.hsla(cx)),
                    )
            })
            .collect();
        h_flex().w_full().h(height).gap(px(gap)).children(parts)
    }
}

/// Past [`MOST`] parts, one part per colour, in the order the colours first come, as long as its
/// parts were together.
fn together(parts: Vec<Segment>) -> Vec<Segment> {
    if parts.len() <= MOST {
        return parts;
    }
    let mut out: Vec<Segment> = Vec::new();
    for p in parts {
        // An empty part has no colour to show.
        let same = |o: &&mut Segment| o.tone == p.tone && (o.filled > 0.) == (p.filled > 0.);
        match out.iter_mut().find(same) {
            Some(o) => {
                o.filled = (o.filled * o.weight + p.filled) / (o.weight + 1.);
                o.weight += 1.;
            }
            None => out.push(p),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn many_parts_become_one_per_colour() {
        let few = vec![Segment::new(Tone::Success, 1.); MOST];
        assert_eq!(together(few.clone()), few);
        let mut many = few;
        many.extend([Segment::new(Tone::Running, 0.); 60]);
        many.extend([Segment::new(Tone::Running, 0.5); 2]);
        let got: Vec<_> = together(many)
            .into_iter()
            .map(|p| (p.tone, p.filled, p.weight))
            .collect();
        assert_eq!(
            got,
            [
                (Tone::Success, 1., 40.),
                (Tone::Running, 0., 60.),
                (Tone::Running, 0.5, 2.)
            ]
        );
    }
}
