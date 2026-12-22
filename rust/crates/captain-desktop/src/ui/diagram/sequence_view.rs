//! Draws a sequence diagram with the flowchart's colours, text and arrows.

use gpui_kit::base::text::MarkdownNode;
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{AnyElement, App, PathBuilder, SharedString, Window, canvas, div, point, px};

use super::fit::{Picture, scale, unit};
use super::layout::Rect;
use super::parse::{Edge, Stroke};
use super::sequence::Sequence;
use super::sequence_layout::{Placed, layout};
use super::view::{Colours, FONT, LABEL_FONT, LINE, measure, paint_edge, place, show};

pub const NAME: &str = "mermaid-sequence";

pub fn draw(node: &MarkdownNode, window: &mut Window, cx: &mut App) -> AnyElement {
    let Some(seq) = node.data::<Sequence>() else {
        return div().into_any_element();
    };
    let placed = layout(seq, &|l| measure(l, FONT, window));
    let c = Colours::of(cx);
    let frames = placed.frames.iter().map(|r| {
        place(*r)
            .rounded(px(6.))
            .border_1()
            .border_color(c.border)
            .into_any_element()
    });
    let people = seq.people.iter().zip(&placed.people).map(|(name, r)| {
        words(name, *r, FONT)
            .rounded(px(4.))
            .border_1()
            .border_color(c.border)
            .bg(c.surface)
            .text_color(c.text)
            .into_any_element()
    });
    let notes = placed.notes.iter().map(|n| {
        words(&n.lines, n.at, LABEL_FONT)
            .rounded(px(3.))
            .border_1()
            .border_dashed()
            .border_color(c.border)
            .bg(c.surface)
            .text_color(c.text)
            .into_any_element()
    });
    let said = placed
        .words
        .iter()
        .filter(|w| w.lines.iter().any(|l| !l.is_empty()))
        .map(|w| {
            words(&w.lines, w.at, LABEL_FONT)
                .bg(c.background)
                .text_color(c.text)
                .into_any_element()
        });
    let lines = lines(&placed, c).into_any_element();
    let parts: Vec<AnyElement> = frames
        .chain([lines])
        .chain(people)
        .chain(notes)
        .chain(said)
        .collect();
    let picture = Picture {
        width: placed.width,
        height: placed.height,
        parts,
    };
    show(node, vec![picture], window, cx)
}

fn words(lines: &[String], r: Rect, size: f32) -> gpui_kit::Div {
    place(r).child(
        v_flex()
            .size_full()
            .items_center()
            .justify_center()
            .text_size(unit(size))
            .line_height(unit(LINE))
            .children(lines.iter().map(|l| {
                div()
                    .whitespace_nowrap()
                    .child(SharedString::from(l.clone()))
            })),
    )
}

/// The participants' lines, the `else` lines and the arrows.
fn lines(placed: &Placed, c: Colours) -> impl IntoElement {
    let mut thin: Vec<[(f32, f32); 2]> = placed
        .people
        .iter()
        .map(|r| {
            let x = r.x + r.w / 2.;
            [(x, r.bottom()), (x, placed.bottom)]
        })
        .collect();
    thin.extend(placed.splits.iter().map(|&(l, r, y)| [(l, y), (r, y)]));
    let arrows: Vec<(Edge, Vec<(f32, f32)>)> = placed
        .arrows
        .iter()
        .map(|a| {
            let edge = Edge {
                from: 0,
                to: 0,
                label: None,
                stroke: if a.dotted {
                    Stroke::Dotted
                } else {
                    Stroke::Solid
                },
                arrow: a.head,
            };
            (edge, a.points.clone())
        })
        .collect();
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let k = scale(window);
            let at = |(x, y): (f32, f32)| bounds.origin + point(px(x * k), px(y * k));
            for [from, to] in &thin {
                let mut b = PathBuilder::stroke(px(1.)).dash_array(&[px(4.), px(4.)]);
                b.move_to(at(*from));
                b.line_to(at(*to));
                if let Ok(path) = b.build() {
                    window.paint_path(path, c.border);
                }
            }
            for (edge, points) in &arrows {
                paint_edge(edge, points, &at, c.muted, window);
            }
        },
    )
    .absolute()
    .size_full()
}
