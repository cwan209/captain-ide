//! Draws an entity-relationship diagram: a small table for each entity, and lines whose ends say
//! how many (crow's foot). A field's type is not shown: the page is for who decides what is kept, and
//! types only made the tables wide (Luke 12/25, on a picture without them: "好太多了").

use gpui_kit::component::{h_flex, v_flex};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, FontWeight, Hsla, PathBuilder, Pixels, Point, SharedString, Window, canvas, div, point, px,
};

use super::erd::{End, Erd, Field, Relation, Table};
use super::erd_layout::layout;
use super::fit::{Picture, scale, unit};
use super::layout::{Placed, Rect};
use super::parse::{Dir, wrapped};
use super::view::{Colours, FONT, LABEL_FONT, LINE, measure, place, tag};

const HEAD: f32 = 24.;
/// Above and below the words of a row.
const ROW_PAD: f32 = 2.;
const SIDE: f32 = 8.;
const GAP: f32 = 10.;
/// A comment longer than this many columns goes on in the next line.
const COMMENT: usize = 26;

pub fn picture(erd: &Erd, dir: Dir, window: &Window, cx: &App) -> Picture {
    let sheets: Vec<Sheet> = erd.tables.iter().map(|t| Sheet::of(t, window)).collect();
    let sizes: Vec<(f32, f32)> = sheets.iter().map(|s| (s.width, s.height)).collect();
    let labels: Vec<Option<(f32, f32)>> = erd
        .relations
        .iter()
        .map(|r| Some((measure(r.label.as_deref()?, LABEL_FONT, window) + 8., LINE)))
        .collect();
    let placed = layout(erd, dir, &sizes, &labels);
    let c = Colours::of(cx);
    let lines = lines(&erd.relations, &placed, c).into_any_element();
    let tables = (erd.tables.iter().zip(&sheets).zip(&placed.nodes))
        .map(|((t, s), r)| s.draw(t, *r, &c).into_any_element());
    let tags = (erd.relations.iter().zip(&placed.labels))
        .filter_map(|(r, at)| Some(tag(r.label.as_deref()?, (*at)?, &c).into_any_element()));
    Picture {
        width: placed.width,
        height: placed.height,
        parts: std::iter::once(lines).chain(tables).chain(tags).collect(),
    }
}

/// A table measured: its columns are the keys, the names and the comments.
struct Sheet {
    width: f32,
    height: f32,
    columns: [f32; 3],
    comments: Vec<Vec<String>>,
}

impl Sheet {
    fn of(table: &Table, window: &Window) -> Self {
        let comments: Vec<Vec<String>> = table
            .fields
            .iter()
            .map(|f| wrapped(&f.comment, COMMENT))
            .collect();
        let mut columns = [0_f32; 3];
        for (f, comment) in table.fields.iter().zip(&comments) {
            let comment = comment.iter().map(|l| measure(l, LABEL_FONT, window));
            let widths = [
                measure(&f.keys.join(" "), LABEL_FONT, window),
                measure(&f.name, FONT, window),
                comment.fold(0., f32::max),
            ];
            for (column, w) in columns.iter_mut().zip(widths) {
                *column = column.max(w);
            }
        }
        let used = columns.iter().filter(|w| **w > 0.);
        let gaps = GAP * used.clone().skip(1).map(|_| 1.).sum::<f32>();
        // Bold words are a little wider than measured.
        let head = measure(&table.name, FONT, window) * 1.12;
        let rows: f32 = comments.iter().map(|c| row_height(c)).sum();
        let foot = if comments.is_empty() { 0. } else { 4. };
        Self {
            width: (used.sum::<f32>() + gaps).max(head).ceil() + 2. * SIDE + 2.,
            height: HEAD + rows + foot + 2.,
            columns,
            comments,
        }
    }

    fn draw(&self, table: &Table, at: Rect, c: &Colours) -> impl IntoElement {
        let fields = table.fields.iter().zip(&self.comments);
        place(at)
            .rounded(px(4.))
            .border_1()
            .border_color(c.border)
            .bg(c.background)
            .overflow_hidden()
            .child(
                v_flex()
                    .size_full()
                    .text_size(unit(FONT))
                    .line_height(unit(LINE))
                    .text_color(c.text)
                    .whitespace_nowrap()
                    .child(
                        h_flex()
                            .flex_none()
                            .h(unit(HEAD))
                            .px(unit(SIDE))
                            .bg(c.surface)
                            .when(!table.fields.is_empty(), |d| {
                                d.border_b_1().border_color(c.border)
                            })
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::from(table.name.clone())),
                    )
                    .children(fields.map(|(f, comment)| self.row(f, comment, c))),
            )
    }

    fn row(&self, f: &Field, comment: &[String], c: &Colours) -> impl IntoElement {
        let [keys, name, note] = self.columns;
        let small = |w: f32| {
            div()
                .flex_none()
                .w(unit(w))
                .text_size(unit(LABEL_FONT))
                .text_color(c.muted)
        };
        let words = |s: &str| SharedString::from(s.to_owned());
        h_flex()
            .items_start()
            .flex_none()
            .h(unit(row_height(comment)))
            .pt(unit(ROW_PAD))
            .px(unit(SIDE))
            .gap(unit(GAP))
            .when(keys > 0., |d| {
                let keys = small(keys).font_weight(FontWeight::MEDIUM);
                d.child(keys.child(words(&f.keys.join(" "))))
            })
            .child(div().flex_none().w(unit(name)).child(words(&f.name)))
            .when(note > 0., |d| {
                d.child(small(note).children(comment.iter().map(|l| div().child(words(l)))))
            })
    }
}

fn row_height(comment: &[String]) -> f32 {
    let lines = u16::try_from(comment.len().max(1)).map_or(1., f32::from);
    lines * LINE + 2. * ROW_PAD
}

type At<'a> = &'a dyn Fn((f32, f32)) -> Point<Pixels>;

fn lines(relations: &[Relation], placed: &Placed, c: Colours) -> impl IntoElement {
    let all: Vec<(Relation, Vec<(f32, f32)>)> = relations
        .iter()
        .cloned()
        .zip(placed.routes.iter().cloned())
        .collect();
    canvas(
        |_, _, _| {},
        move |bounds, (), window, _| {
            let k = scale(window);
            let at = |(x, y): (f32, f32)| bounds.origin + point(px(x * k), px(y * k));
            for (r, route) in &all {
                stroke(route, r.dashed, &at, c.muted, window);
                if let [first, second, .., before, last] = route[..] {
                    end(r.from_end, first, second, &at, &c, window);
                    end(r.to_end, last, before, &at, &c, window);
                }
            }
        },
    )
    .absolute()
    .size_full()
}

fn stroke(points: &[(f32, f32)], dashed: bool, at: At<'_>, colour: Hsla, window: &mut Window) {
    let Some((first, rest)) = points.split_first() else {
        return;
    };
    let mut b = PathBuilder::stroke(px(1.25));
    if dashed {
        b = b.dash_array(&[px(3.), px(3.)]);
    }
    b.move_to(at(*first));
    for p in rest {
        b.line_to(at(*p));
    }
    if let Ok(path) = b.build() {
        window.paint_path(path, colour);
    }
}

/// The signs where a line meets its table at `tip`, coming from `from`: nearest to the table one
/// (a bar) or many (a foot), then none (a circle) or at least one (a bar).
fn end(end: End, tip: (f32, f32), from: (f32, f32), at: At<'_>, c: &Colours, window: &mut Window) {
    let (dx, dy) = (from.0 - tip.0, from.1 - tip.1);
    let len = dx.hypot(dy).max(0.001);
    let (ux, uy) = (dx / len, dy / len);
    // `along` the line away from the table, `side` across it.
    let spot = |along: f32, side: f32| {
        (
            tip.0 + ux * along - uy * side,
            tip.1 + uy * along + ux * side,
        )
    };
    let mut line = |a, b| stroke(&[a, b], false, at, c.muted, window);
    if end.many {
        line(spot(10., 0.), spot(0., 5.));
        line(spot(10., 0.), spot(0., -5.));
    } else {
        line(spot(6., 5.), spot(6., -5.));
    }
    let second = if end.many { 14. } else { 11. };
    if !end.maybe_none {
        line(spot(second, 5.), spot(second, -5.));
        return;
    }
    let ring: Vec<Point<Pixels>> = (0..16_u8)
        .map(|i| {
            let turn = f32::from(i) * std::f32::consts::TAU / 16.;
            at(spot(14. + 3.5 * turn.cos(), 3.5 * turn.sin()))
        })
        .collect();
    for (mut b, colour) in [
        (PathBuilder::fill(), c.background),
        (PathBuilder::stroke(px(1.25)), c.muted),
    ] {
        b.add_polygon(&ring, true);
        if let Ok(path) = b.build() {
            window.paint_path(path, colour);
        }
    }
}
