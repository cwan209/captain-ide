//! Where the tables and lines of an entity-relationship diagram go. Related tables are laid out
//! as a flowchart; tables without any relation stand in rows below it.

use super::compound;
use super::erd::Erd;
use super::layout::{MARGIN, Placed, Rect};
use super::parse::{Dir, Edge, Graph, Node, Shape, Stroke};

/// A line leaves its table straight for this long: the room of a crow's foot and a circle.
pub(super) const STUB: f32 = 20.;
const GAP: f32 = 22.;
/// Tables without relations fill rows at least this wide.
const ROW: f32 = 560.;

/// `sizes` has one (width, height) per table, `labels` one entry per relation.
#[must_use]
pub fn layout(erd: &Erd, dir: Dir, sizes: &[(f32, f32)], labels: &[Option<(f32, f32)>]) -> Placed {
    let has = |i: usize, itself: bool| {
        erd.relations
            .iter()
            .any(|r| (r.from == i || r.to == i) && (!itself || r.from == r.to))
    };
    let (related, alone): (Vec<usize>, Vec<usize>) =
        (0..erd.tables.len()).partition(|&i| has(i, false));
    let place_of = |i: usize| related.iter().position(|&r| r == i).unwrap_or(0);
    let size = |i: usize| sizes.get(i).copied().unwrap_or((80., 24.));
    let graph = Graph {
        dir,
        nodes: related.iter().map(|_| node()).collect(),
        edges: (erd.relations.iter())
            .map(|r| Edge {
                from: place_of(r.from),
                to: place_of(r.to),
                label: None,
                stroke: Stroke::Solid,
                arrow: false,
            })
            .collect(),
        groups: Vec::new(),
    };
    // Laid out larger than they are, so that every line has its straight end.
    let room = |i: usize| {
        let stub = |here: bool| if here || has(i, true) { STUB } else { 0. };
        (stub(dir.sideways()), stub(!dir.sideways()))
    };
    let roomy: Vec<(f32, f32)> = related
        .iter()
        .map(|&i| {
            let ((w, h), (x, y)) = (size(i), room(i));
            (w + 2. * x, h + 2. * y)
        })
        .collect();
    let mut placed = compound::layout(&graph, &roomy, labels);
    let mut nodes = vec![Rect::default(); erd.tables.len()];
    for (&i, r) in related.iter().zip(&placed.nodes) {
        let (x, y) = room(i);
        nodes[i] = Rect {
            x: r.x + x,
            y: r.y + y,
            w: r.w - 2. * x,
            h: r.h - 2. * y,
        };
    }
    placed.nodes = nodes;
    for (r, route) in erd.relations.iter().zip(&mut placed.routes) {
        if let (Some(&first), Some(&last)) = (route.first(), route.last()) {
            route.insert(0, onto(placed.nodes[r.from], first));
            route.push(onto(placed.nodes[r.to], last));
        }
    }
    rows(&mut placed, &alone, &size);
    placed
}

fn node() -> Node {
    Node {
        id: String::new(),
        label: Vec::new(),
        shape: Shape::Box,
        group: None,
        part: None,
    }
}

/// The point of the table's border nearest to `p`.
fn onto(r: Rect, p: (f32, f32)) -> (f32, f32) {
    (p.0.clamp(r.x, r.right()), p.1.clamp(r.y, r.bottom()))
}

fn rows(placed: &mut Placed, alone: &[usize], size: &dyn Fn(usize) -> (f32, f32)) {
    let widest = placed.width.max(ROW);
    let mut top = if alone.len() == placed.nodes.len() {
        MARGIN
    } else {
        placed.height + GAP
    };
    let (mut left, mut tallest) = (MARGIN, 0_f32);
    for &i in alone {
        let (w, h) = size(i);
        if left > MARGIN && left + w > widest {
            top += tallest + GAP;
            (left, tallest) = (MARGIN, 0.);
        }
        placed.nodes[i] = Rect {
            x: left,
            y: top,
            w,
            h,
        };
        left += w + GAP;
        tallest = tallest.max(h);
        placed.width = placed.width.max(left - GAP + MARGIN);
        placed.height = placed.height.max(top + h + MARGIN);
    }
}

#[cfg(test)]
#[path = "erd_layout_tests.rs"]
mod tests;
