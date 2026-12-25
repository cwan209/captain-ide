//! Draws Mermaid diagrams in a Markdown document: ```` ```mermaid ```` code blocks become a
//! custom block whose text is still the code (so the page's text and comment offsets don't move
//! and select-all copies the source). A block that does not parse stays a code block.

use std::rc::Rc;
use std::sync::Arc;

use gpui_kit::base::text::{
    MarkdownExtensions, MarkdownNode, MarkdownParseContext, markdown_ast as mdast,
};
use gpui_kit::component::v_flex;
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Hsla, PathBuilder, Pixels, Point, SharedString, TestSupportExt as _, TextRun,
    Window, canvas, div, point, px,
};

use super::compound::layout;
use super::erd::{self, Erd};
use super::erd_view;
use super::fit::{Fit, Open, Picture, scale, unit};
use super::layout::{Placed, Rect};
use super::parse::{Dir, Edge, Graph, Shape, Stroke, parse};
use super::sequence::{self, Sequence};
use super::sequence_view;
use crate::ui::tone::Tone;

const NAME: &str = "mermaid";
pub(super) const FONT: f32 = 12.;
pub(super) const LINE: f32 = 16.;
pub(super) const LABEL_FONT: f32 = 11.;
const ARROW: f32 = 8.;

/// What a Mermaid block says, read.
#[derive(Debug)]
pub enum Drawing {
    Flow(Graph),
    Sequence(Sequence),
    Erd(Erd),
}

/// A click on a diagram.
pub type OnOpen = Arc<dyn Fn(Arc<Drawing>, &mut App) + Send + Sync>;

/// Adds the diagram block to `ext`.
#[must_use]
pub fn with_diagrams(ext: MarkdownExtensions) -> MarkdownExtensions {
    ext.block_parser(read)
        .block_renderer(NAME, |node, window, cx| draw(node, None, window, cx))
}

/// The same, where a click opens one larger.
#[must_use]
pub fn with_opening_diagrams(ext: MarkdownExtensions, on_open: OnOpen) -> MarkdownExtensions {
    ext.block_parser(read)
        .block_renderer(NAME, move |node, window, cx| {
            draw(node, Some(&on_open), window, cx)
        })
}

fn read(node: &mdast::Node, cx: &MarkdownParseContext<'_>) -> Option<MarkdownNode> {
    let mdast::Node::Code(code) = node else {
        return None;
    };
    if !code.lang.as_deref()?.trim().eq_ignore_ascii_case(NAME) {
        return None;
    }
    let source = cx.node_source(node).unwrap_or(&code.value).to_owned();
    let drawing = Drawing::read(&code.value)?;
    let node = MarkdownNode::new(NAME, Arc::new(drawing));
    Some(node.text(code.value.clone()).markdown(source))
}

impl Drawing {
    fn read(src: &str) -> Option<Self> {
        let flow = parse(src).map(Self::Flow);
        flow.or_else(|_| sequence::parse(src).map(Self::Sequence))
            .or_else(|_| erd::parse(src).map(Self::Erd))
            .ok()
    }

    /// As its author wrote it, however wide.
    pub(super) fn picture(&self, window: &Window, cx: &App) -> Picture {
        match self {
            Self::Flow(graph) => picture(graph, window, cx),
            Self::Sequence(seq) => sequence_view::picture(seq, window, cx),
            Self::Erd(erd) => erd_view::picture(erd, erd.across(), window, cx),
        }
    }

    /// A row of boxes that is too wide for a narrow panel still fits as a column.
    fn turned(&self, window: &Window, cx: &App) -> Option<Picture> {
        let graph = match self {
            Self::Flow(graph) => graph,
            Self::Erd(erd) if erd.across().sideways() => {
                return Some(erd_view::picture(erd, Dir::Down, window, cx));
            }
            Self::Erd(_) | Self::Sequence(_) => return None,
        };
        let dir = match graph.dir {
            Dir::Right => Dir::Down,
            Dir::Left => Dir::Up,
            Dir::Down | Dir::Up => return None,
        };
        let graph = Graph {
            dir,
            ..graph.clone()
        };
        Some(picture(&graph, window, cx))
    }
}

/// Puts a diagram in the document; its id tells it from the others there.
fn draw(
    node: &MarkdownNode,
    on_open: Option<&OnOpen>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let Some(drawing) = node.data::<Arc<Drawing>>() else {
        return div().into_any_element();
    };
    let mut pictures = vec![drawing.picture(window, cx)];
    pictures.extend(drawing.turned(window, cx));
    let start = node.source_range().map_or(0, |r| r.start);
    let open = on_open.map(|open| {
        let (open, drawing) = (Arc::clone(open), Arc::clone(drawing));
        Box::new(move |cx: &mut App| open(Arc::clone(&drawing), cx)) as Open
    });
    Fit::new(format!("diagram-{start}"), pictures, open, window, cx).into_any_element()
}

/// What a click on a node does; it gets the node's place in the graph.
pub type Pick = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// Where the boxes and arrows of a graph go, by the size of each box.
pub type Place = fn(&Graph, &[(f32, f32)]) -> Placed;

/// A graph that was not written as text, placed by `place`, whose boxes can be clicked. Their ids
/// are `id-<node id>`.
#[must_use]
pub fn clickable(
    id: &str,
    graph: &Graph,
    place: Place,
    pick: &Pick,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let placed = place(graph, &sizes(graph, window));
    let picture = painted(graph, &placed, Some((id, pick)), cx);
    Fit::new(id.to_owned(), vec![picture], None, window, cx).into_any_element()
}

fn sizes(graph: &Graph, window: &Window) -> Vec<(f32, f32)> {
    let nodes = graph.nodes.iter();
    nodes.map(|n| box_size(n.shape, &n.label, window)).collect()
}

fn picture(graph: &Graph, window: &Window, cx: &App) -> Picture {
    let labels: Vec<Option<(f32, f32)>> = graph
        .edges
        .iter()
        .map(|e| {
            e.label.as_ref().map(|l| {
                let w = measure(l, LABEL_FONT, window);
                (w + 8., LINE)
            })
        })
        .collect();
    painted(
        graph,
        &layout(graph, &sizes(graph, window), &labels),
        None,
        cx,
    )
}

fn painted(graph: &Graph, placed: &Placed, pick: Option<(&str, &Pick)>, cx: &App) -> Picture {
    let colours = Colours::of(cx);
    let frames = graph
        .groups
        .iter()
        .zip(&placed.groups)
        .map(|(g, r)| frame(&g.title, *r, &colours.of_part(g.part, cx)).into_any_element());
    let boxes = graph
        .nodes
        .iter()
        .zip(&placed.nodes)
        .enumerate()
        .map(|(i, (n, r))| {
            let b = node_box(n.shape, &n.label, *r, &colours.of_part(n.part, cx));
            let Some((id, pick)) = pick else {
                return b.into_any_element();
            };
            let pick = Rc::clone(pick);
            b.id(SharedString::from(format!("{id}-{}", n.id)))
                .test_support()
                .cursor_pointer()
                .hover(|s| s.border_color(colours.text))
                .on_click(move |_, window, cx| pick(i, window, cx))
                .into_any_element()
        });
    let tags =
        graph.edges.iter().zip(&placed.labels).filter_map(|(e, r)| {
            Some(tag(e.label.as_deref()?, (*r)?, &colours).into_any_element())
        });
    let lines = lines(graph, placed, &colours, cx).into_any_element();
    Picture {
        width: placed.width,
        height: placed.height,
        parts: frames.chain([lines]).chain(boxes).chain(tags).collect(),
    }
}

#[derive(Clone, Copy)]
pub(super) struct Colours {
    pub text: Hsla,
    pub muted: Hsla,
    pub border: Hsla,
    pub surface: Hsla,
    pub background: Hsla,
}

impl Colours {
    pub fn of(cx: &App) -> Self {
        Self {
            text: Tone::Text.hsla(cx),
            muted: Tone::Muted.hsla(cx),
            border: Tone::Muted.hsla(cx).opacity(0.6),
            surface: Tone::Surface.hsla(cx),
            background: Tone::Background.hsla(cx),
        }
    }

    /// The same for what belongs to a part of the plan: a tint of its colour, words as before.
    fn of_part(self, part: Option<u8>, cx: &App) -> Self {
        let Some(part) = part else {
            return self;
        };
        let own = Tone::Part(part).hsla(cx);
        Self {
            border: own,
            surface: own.opacity(0.16),
            ..self
        }
    }
}

pub(super) fn measure(text: &str, size: f32, window: &Window) -> f32 {
    let font = window.text_style().font();
    let run = TextRun {
        len: text.len(),
        font,
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let shaped = window.text_system().shape_line(
        SharedString::from(text.to_owned()),
        px(size),
        &[run],
        None,
    );
    f32::from(shaped.width).ceil()
}

/// Text plus padding; diamonds and hexagons need room for their slanted sides.
fn box_size(shape: Shape, label: &[String], window: &Window) -> (f32, f32) {
    let w = label
        .iter()
        .map(|l| measure(l, FONT, window))
        .fold(0., f32::max);
    let lines = u16::try_from(label.len().max(1)).map_or(1., f32::from);
    let (w, h) = (w + 24., lines * LINE + 14.);
    match shape {
        Shape::Diamond => (w + h, h * 1.6),
        Shape::Hexagon => (w + h * 0.6, h),
        Shape::Circle => {
            let d = w.max(h);
            (d, d)
        }
        Shape::Cylinder => (w, h + 8.),
        _ => (w, h),
    }
}

pub(super) fn place(r: Rect) -> gpui_kit::Div {
    div()
        .absolute()
        .left(unit(r.x))
        .top(unit(r.y))
        .w(unit(r.w))
        .h(unit(r.h))
}

fn frame(title: &str, r: Rect, c: &Colours) -> impl IntoElement {
    place(r)
        .rounded(px(8.))
        .border_1()
        .border_dashed()
        .border_color(c.border)
        .bg(c.surface.opacity(0.35))
        .px_2()
        .pt_0p5()
        .text_size(unit(LABEL_FONT))
        .text_color(c.muted)
        .child(SharedString::from(title.to_owned()))
}

fn node_box(shape: Shape, label: &[String], r: Rect, c: &Colours) -> gpui_kit::Div {
    let text = v_flex()
        .size_full()
        .items_center()
        .justify_center()
        .text_size(unit(FONT))
        .line_height(unit(LINE))
        .text_color(c.text)
        .children(label.iter().map(|l| {
            div()
                .whitespace_nowrap()
                .child(SharedString::from(l.clone()))
        }));
    // Diamonds and hexagons are painted with the lines; their box only holds the text.
    if matches!(shape, Shape::Diamond | Shape::Hexagon) {
        return place(r).child(text);
    }
    let radius = match shape {
        Shape::Round => 10.,
        Shape::Stadium | Shape::Circle => r.h / 2.,
        Shape::Cylinder => 12.,
        _ => 4.,
    };
    let b = place(r)
        .rounded(px(radius))
        .border_1()
        .border_color(c.border)
        .bg(c.surface);
    let b = if shape == Shape::Cylinder {
        b.border_t_4()
    } else {
        b
    };
    b.child(text)
}

pub(super) fn tag(text: &str, r: Rect, c: &Colours) -> impl IntoElement {
    place(r)
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(3.))
        .bg(c.background)
        .text_size(unit(LABEL_FONT))
        .text_color(c.muted)
        .whitespace_nowrap()
        .child(SharedString::from(text.to_owned()))
}

/// Edges, arrowheads and the outlines of diamonds and hexagons, in one canvas under the boxes.
fn lines(graph: &Graph, placed: &Placed, c: &Colours, cx: &App) -> impl IntoElement {
    let edges: Vec<(Edge, Vec<(f32, f32)>)> = graph
        .edges
        .iter()
        .cloned()
        .zip(placed.routes.iter().cloned())
        .collect();
    let polygons: Vec<(Vec<(f32, f32)>, Colours)> = graph
        .nodes
        .iter()
        .zip(&placed.nodes)
        .filter_map(|(n, r)| Some((polygon(n.shape, *r)?, c.of_part(n.part, cx))))
        .collect();
    let c = *c;
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let k = scale(window);
            let at = |(x, y): (f32, f32)| bounds.origin + point(px(x * k), px(y * k));
            for (e, pts) in &edges {
                paint_edge(e, pts, &at, c.muted, window);
            }
            for (poly, c) in &polygons {
                let pts: Vec<Point<Pixels>> = poly.iter().map(|p| at(*p)).collect();
                let mut fill = PathBuilder::fill();
                fill.add_polygon(&pts, true);
                if let Ok(path) = fill.build() {
                    window.paint_path(path, c.surface);
                }
                let mut line = PathBuilder::stroke(px(1.));
                line.add_polygon(&pts, true);
                if let Ok(path) = line.build() {
                    window.paint_path(path, c.border);
                }
            }
        },
    )
    .absolute()
    .size_full()
}

fn polygon(shape: Shape, r: Rect) -> Option<Vec<(f32, f32)>> {
    let (cx, cy) = (r.x + r.w / 2., r.y + r.h / 2.);
    match shape {
        Shape::Diamond => Some(vec![
            (cx, r.y),
            (r.right(), cy),
            (cx, r.bottom()),
            (r.x, cy),
        ]),
        Shape::Hexagon => {
            let k = r.h * 0.3;
            Some(vec![
                (r.x + k, r.y),
                (r.right() - k, r.y),
                (r.right(), cy),
                (r.right() - k, r.bottom()),
                (r.x + k, r.bottom()),
                (r.x, cy),
            ])
        }
        _ => None,
    }
}

pub(super) fn paint_edge(
    e: &Edge,
    pts: &[(f32, f32)],
    at: &dyn Fn((f32, f32)) -> Point<Pixels>,
    colour: Hsla,
    window: &mut Window,
) {
    let (Some(&end), Some(&before)) = (
        pts.last(),
        pts.len().checked_sub(2).and_then(|i| pts.get(i)),
    ) else {
        return;
    };
    let (dx, dy) = (end.0 - before.0, end.1 - before.1);
    let len = dx.hypot(dy).max(0.001);
    let (ux, uy) = (dx / len, dy / len);
    // The line stops where the arrowhead starts, so it does not poke through the tip.
    let tip_base = (end.0 - ux * ARROW, end.1 - uy * ARROW);
    let width = if e.stroke == Stroke::Thick { 2.5 } else { 1.25 };
    let mut b = PathBuilder::stroke(px(width));
    if e.stroke == Stroke::Dotted {
        b = b.dash_array(&[px(3.), px(3.)]);
    }
    b.move_to(at(pts[0]));
    for &p in &pts[1..pts.len() - 1] {
        b.line_to(at(p));
    }
    b.line_to(at(if e.arrow { tip_base } else { end }));
    if let Ok(path) = b.build() {
        window.paint_path(path, colour);
    }
    if e.arrow {
        let half = ARROW / 2.;
        let head = [
            at(end),
            at((tip_base.0 - uy * half, tip_base.1 + ux * half)),
            at((tip_base.0 + uy * half, tip_base.1 - ux * half)),
        ];
        let mut f = PathBuilder::fill();
        f.add_polygon(&head, true);
        if let Ok(path) = f.build() {
            window.paint_path(path, colour);
        }
    }
}
