//! Where the tables and lines of an entity-relationship diagram go. Tables that hang together are
//! laid out as a flowchart of their own; these islands, and tables without any relation, then fill
//! the width beside each other, so that a data model is seen at one glance.

use super::compound;
use super::erd::Erd;
use super::layout::{MARGIN, Placed, Rect};
use super::parse::{Dir, Edge, Graph, Node, Shape, Stroke};

/// A line leaves its table straight for this long: the room of a crow's foot and a circle.
pub(super) const STUB: f32 = 20.;
const GAP: f32 = 28.;
/// The width to fill: a page's column, and a narrow panel.
const WIDE: f32 = 690.;
const NARROW: f32 = 440.;
/// With more islands than this, each way to turn them is not tried.
const TURNED: usize = 6;

/// Where each island starts.
type Corners = Vec<(f32, f32)>;
type Labels<'a> = &'a [Option<(f32, f32)>];

/// `sizes` has one (width, height) per table, `labels` one entry per relation.
#[must_use]
pub fn layout(erd: &Erd, dir: Dir, sizes: &[(f32, f32)], labels: Labels<'_>) -> Placed {
    let islands = islands(erd);
    let along: Vec<Placed> = (islands.iter())
        .map(|i| island(erd, i, dir, sizes, labels))
        .collect();
    // The author asked for one direction, or the width is short: then only that one.
    let free = erd.dir.is_none() && dir.sideways();
    let turned: Vec<Option<Placed>> = (islands.iter())
        .map(|i| {
            (free && i.len() > 1 && islands.len() <= TURNED)
                .then(|| island(erd, i, Dir::Down, sizes, labels))
        })
        .collect();
    let widest = if dir.sideways() { WIDE } else { NARROW };
    let ways = 1_u32 << islands.len().min(TURNED);
    let mut best: Option<(f32, Vec<&Placed>, Corners)> = None;
    for way in 0..ways {
        let mut turns = (0..).map(|bit| way >> bit & 1 == 1);
        let mut shown = Vec::with_capacity(islands.len());
        for (a, t) in along.iter().zip(&turned) {
            match (turns.next().unwrap_or(false), t) {
                (true, Some(t)) => shown.push(t),
                // The same as another way.
                (true, None) => break,
                (false, _) => shown.push(a),
            }
        }
        if shown.len() < islands.len() {
            continue;
        }
        let boxes: Vec<(f32, f32)> = shown.iter().map(|p| (p.width, p.height)).collect();
        for tallest_first in [false, true] {
            let (at, (w, h)) = fill(&boxes, widest, tallest_first);
            // Too wide is worse than too high; between equals the first, as its author has it.
            let cost = h + 4. * (w - widest).max(0.);
            if best.as_ref().is_none_or(|b| cost < b.0 - 1.) {
                best = Some((cost, shown.clone(), at));
            }
        }
    }
    let (_, shown, at) = best.unwrap_or_default();
    join(erd, &islands, &shown, &at)
}

/// The tables that hang together by relations, each group and the groups in the author's order.
fn islands(erd: &Erd) -> Vec<Vec<usize>> {
    let mut of: Vec<usize> = (0..erd.tables.len()).collect();
    for r in &erd.relations {
        let (a, b) = (of[r.from].min(of[r.to]), of[r.from].max(of[r.to]));
        for x in &mut of {
            if *x == b {
                *x = a;
            }
        }
    }
    let all = |first: usize| (0..of.len()).filter(|&i| of[i] == first).collect();
    let found = (0..of.len()).map(all);
    found.filter(|i: &Vec<usize>| !i.is_empty()).collect()
}

/// Where each box goes, and the width and height of all: as high up as there is room, then left.
fn fill(boxes: &[(f32, f32)], widest: f32, tallest_first: bool) -> (Corners, (f32, f32)) {
    let mut order: Vec<usize> = (0..boxes.len()).collect();
    if tallest_first {
        order.sort_by(|&a, &b| boxes[b].1.total_cmp(&boxes[a].1));
    }
    let mut at = vec![(0., 0.); boxes.len()];
    let mut done: Vec<Rect> = Vec::new();
    for i in order {
        let (w, h) = boxes[i];
        let lefts = std::iter::once(0.).chain(done.iter().map(|d| d.right() + GAP));
        let spot = lefts
            .filter(|x| *x == 0. || x + w <= widest)
            .map(|x| {
                let above = done
                    .iter()
                    .filter(|d| d.x < x + w + GAP && x < d.right() + GAP);
                (above.map(|d| d.bottom() + GAP).fold(0., f32::max), x)
            })
            .min_by(|a, b| a.0.total_cmp(&b.0).then(a.1.total_cmp(&b.1)));
        let (y, x) = spot.unwrap_or_default();
        at[i] = (x, y);
        done.push(Rect { x, y, w, h });
    }
    let size = done.iter().fold((0_f32, 0_f32), |s, d| {
        (s.0.max(d.right()), s.1.max(d.bottom()))
    });
    (at, size)
}

/// The islands at their places, as one drawing.
fn join(erd: &Erd, islands: &[Vec<usize>], shown: &[&Placed], at: &[(f32, f32)]) -> Placed {
    let mut all = Placed {
        nodes: vec![Rect::default(); erd.tables.len()],
        routes: vec![Vec::new(); erd.relations.len()],
        labels: vec![None; erd.relations.len()],
        groups: Vec::new(),
        width: 0.,
        height: 0.,
    };
    for ((tables, p), (x, y)) in islands.iter().zip(shown).zip(at) {
        let (x, y) = (x + MARGIN, y + MARGIN);
        let moved = |r: &Rect| Rect {
            x: r.x + x,
            y: r.y + y,
            ..*r
        };
        for (&t, r) in tables.iter().zip(&p.nodes) {
            all.nodes[t] = moved(r);
        }
        for (k, i) in relations(erd, tables).enumerate() {
            all.routes[i] = p.routes[k].iter().map(|q| (q.0 + x, q.1 + y)).collect();
            all.labels[i] = p.labels[k].as_ref().map(moved);
        }
        all.width = all.width.max(x + p.width + MARGIN);
        all.height = all.height.max(y + p.height + MARGIN);
    }
    all
}

/// The relations between these tables, by their place in the diagram.
fn relations<'a>(erd: &'a Erd, tables: &'a [usize]) -> impl Iterator<Item = usize> + 'a {
    (0..erd.relations.len()).filter(|&i| tables.contains(&erd.relations[i].from))
}

/// Tables that hang together, from the corner on, without a margin.
fn island(
    erd: &Erd,
    tables: &[usize],
    dir: Dir,
    sizes: &[(f32, f32)],
    labels: Labels<'_>,
) -> Placed {
    let size = |i: usize| sizes.get(i).copied().unwrap_or((80., 24.));
    let place_of = |i: usize| tables.iter().position(|&t| t == i).unwrap_or(0);
    let lines: Vec<usize> = relations(erd, tables).collect();
    let graph = Graph {
        dir,
        nodes: tables.iter().map(|_| node()).collect(),
        edges: (lines.iter())
            .map(|&i| Edge {
                from: place_of(erd.relations[i].from),
                to: place_of(erd.relations[i].to),
                label: None,
                stroke: Stroke::Solid,
                arrow: false,
            })
            .collect(),
        groups: Vec::new(),
    };
    // Laid out larger than they are, so that every line has its straight end.
    let room = |i: usize| {
        let itself = lines.iter().any(|&l| {
            let r = &erd.relations[l];
            r.from == i && r.to == i
        });
        let stub = |here: bool| {
            if (here && !lines.is_empty()) || itself {
                STUB
            } else {
                0.
            }
        };
        (stub(dir.sideways()), stub(!dir.sideways()))
    };
    let roomy: Vec<(f32, f32)> = (tables.iter())
        .map(|&i| {
            let ((w, h), (x, y)) = (size(i), room(i));
            (w + 2. * x, h + 2. * y)
        })
        .collect();
    let labels: Vec<_> = (lines.iter())
        .map(|&i| labels.get(i).copied().flatten())
        .collect();
    let mut placed = compound::layout(&graph, &roomy, &labels);
    for (&i, r) in tables.iter().zip(&mut placed.nodes) {
        let (x, y) = room(i);
        *r = Rect {
            x: r.x + x,
            y: r.y + y,
            w: r.w - 2. * x,
            h: r.h - 2. * y,
        };
    }
    for (e, route) in graph.edges.iter().zip(&mut placed.routes) {
        if let (Some(&first), Some(&last)) = (route.first(), route.last()) {
            route.insert(0, onto(placed.nodes[e.from], first));
            route.push(onto(placed.nodes[e.to], last));
        }
    }
    cropped(placed)
}

/// Without the room around it, which would make islands stand far apart.
fn cropped(mut p: Placed) -> Placed {
    let rects = || p.nodes.iter().chain(p.labels.iter().flatten());
    let corners = rects().flat_map(|r| [(r.x, r.y), (r.right(), r.bottom())]);
    let points: Vec<(f32, f32)> = corners.chain(p.routes.iter().flatten().copied()).collect();
    let least = |of: fn(&(f32, f32)) -> f32| points.iter().map(of).fold(f32::MAX, f32::min);
    let most = |of: fn(&(f32, f32)) -> f32| points.iter().map(of).fold(0., f32::max);
    let (x, y) = (least(|q| q.0), least(|q| q.1));
    (p.width, p.height) = (most(|q| q.0) - x, most(|q| q.1) - y);
    for r in p.nodes.iter_mut().chain(p.labels.iter_mut().flatten()) {
        (r.x, r.y) = (r.x - x, r.y - y);
    }
    for q in p.routes.iter_mut().flatten() {
        *q = (q.0 - x, q.1 - y);
    }
    p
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

#[cfg(test)]
#[path = "erd_layout_tests.rs"]
mod tests;
