//! Lays out a flowchart with groups: each `subgraph` is laid out on its own and then stands in
//! its parent's level as one box of its size, so a group's frame never covers boxes that are not
//! in it. An edge into or out of a group is laid out in pieces: inside the group it runs between
//! the member and a port on the group's first or last rank, so it goes round the other members,
//! and the outer level carries it on from the frame.

use super::layout::{PAD, Placed, Rect, TITLE, back_edges, flat};
use super::parse::{Edge, Graph, Node, Shape};

/// `node_sizes` and `label_sizes` are (width, height) as drawn; `label_sizes` has one entry per
/// edge.
#[must_use]
pub fn layout(g: &Graph, node_sizes: &[(f32, f32)], label_sizes: &[Option<(f32, f32)>]) -> Placed {
    let mut out = Placed {
        nodes: vec![Rect::default(); g.nodes.len()],
        routes: vec![Vec::new(); g.edges.len()],
        labels: vec![None; g.edges.len()],
        groups: vec![Rect::default(); g.groups.len()],
        ..Placed::default()
    };
    let mut pieces = Pieces {
        out: vec![Vec::new(); g.edges.len()],
        into: vec![Vec::new(); g.edges.len()],
    };
    let mut cx = Cx {
        g,
        sizes: node_sizes,
        label_sizes,
        out: &mut out,
        pieces: &mut pieces,
    };
    let (w, h) = level(&mut cx, None, (0., 0.), 0, &Sides::default());
    out.width = w;
    out.height = h;
    out
}

#[derive(Clone, Copy, PartialEq)]
enum Item {
    Node(usize),
    Group(usize),
}

/// Groups nest at most this deep; deeper ones (or a parent loop) lay out flat.
const DEPTH: usize = 8;

/// The parts of edges that cross a frame, laid out so far: per edge, from the source to the
/// frame it has got out of (`out`), and from the frame it has got into to the target (`into`).
struct Pieces {
    out: Vec<Vec<(f32, f32)>>,
    into: Vec<Vec<(f32, f32)>>,
}

struct Cx<'a> {
    g: &'a Graph,
    sizes: &'a [(f32, f32)],
    label_sizes: &'a [Option<(f32, f32)>],
    out: &'a mut Placed,
    pieces: &'a mut Pieces,
}

/// Per edge, whether it leaves its source's group (`out`) or enters its target's (`into`) on
/// the group's last rank, as the outer level draws it; otherwise on the first.
#[derive(Default)]
struct Sides {
    out: Vec<bool>,
    into: Vec<bool>,
}

/// How an edge meets one level.
#[derive(Clone, Copy, PartialEq)]
enum Way {
    Within,
    Leaves,
    Enters,
}

/// Lays out what sits directly in `scope`, writes it into `out` moved by `at`, and returns the
/// level's size.
fn level(
    cx: &mut Cx,
    scope: Option<usize>,
    at: (f32, f32),
    depth: usize,
    outer: &Sides,
) -> (f32, f32) {
    let g = cx.g;
    let items = items_of(g, scope, depth);
    let index = |it: Item| items.iter().position(|x| *x == it);
    let mut lg = Graph {
        dir: g.dir,
        nodes: items
            .iter()
            .map(|it| Node {
                id: String::new(),
                label: Vec::new(),
                shape: match *it {
                    Item::Node(n) => g.nodes[n].shape,
                    Item::Group(_) => Shape::Box,
                },
                group: None,
                part: None,
            })
            .collect(),
        edges: Vec::new(),
        groups: Vec::new(),
    };
    let mut origin: Vec<(usize, Way, bool)> = Vec::new();
    let mut labels = Vec::new();
    let mut last = vec![false; items.len()];
    let side = |v: &[bool], ei: usize| v.get(ei).copied();
    for (ei, e) in g.edges.iter().enumerate() {
        let a = item_of(g, e.from, scope, depth).and_then(index);
        let b = item_of(g, e.to, scope, depth).and_then(index);
        // A port is a dot on the first or last rank where the edge crosses the frame, on the
        // side the outer level draws it. An edge into a last-rank port runs backwards here and
        // is turned round after.
        let (from, to, way, back) = match (a, b) {
            (Some(a), Some(b)) => (a, b, Way::Within, false),
            (Some(a), None) if scope.is_some() => match side(&outer.out, ei) {
                Some(false) => (port(&mut lg, &mut last, false), a, Way::Leaves, true),
                _ => (a, port(&mut lg, &mut last, true), Way::Leaves, false),
            },
            (None, Some(b)) if scope.is_some() => match side(&outer.into, ei) {
                Some(true) => (b, port(&mut lg, &mut last, true), Way::Enters, true),
                _ => (port(&mut lg, &mut last, false), b, Way::Enters, false),
            },
            _ => continue,
        };
        // Within one child group (a self-loop on a member too), the group's own level draws it.
        if from == to && (e.from != e.to || !matches!(items[from], Item::Node(_))) {
            continue;
        }
        lg.edges.push(Edge {
            from,
            to,
            ..e.clone()
        });
        origin.push((ei, way, back));
        labels.push(if way == Way::Within {
            cx.label_sizes.get(ei).copied().flatten()
        } else {
            None
        });
    }
    // Which side of each child group the edges cross here: a route leaves its upper end's
    // bottom and enters its lower end's top, and back edges are drawn the other way up.
    let flipped = back_edges(&lg, lg.nodes.len());
    let mut sides = Sides {
        out: vec![true; g.edges.len()],
        into: vec![false; g.edges.len()],
    };
    for (&(ei, _, back), &up) in origin.iter().zip(&flipped) {
        sides.out[ei] = back == up;
        sides.into[ei] = back != up;
    }
    // Inner levels next, at the origin; they move once their box is placed.
    let mut item_sizes = Vec::with_capacity(lg.nodes.len());
    for it in &items {
        match *it {
            Item::Node(n) => item_sizes.push(cx.sizes.get(n).copied().unwrap_or((40., 24.))),
            Item::Group(gi) => {
                let (w, h) = level(cx, Some(gi), (0., 0.), depth + 1, &sides);
                item_sizes.push((w + 2. * PAD, h + 2. * PAD + TITLE));
            }
        }
    }
    item_sizes.resize(lg.nodes.len(), (0., 0.));
    let p = flat(&lg, &item_sizes, &labels, &last);
    let shift = |r: Rect| Rect {
        x: r.x + at.0,
        y: r.y + at.1,
        ..r
    };
    for (it, r) in items.iter().zip(&p.nodes) {
        match *it {
            Item::Node(n) => cx.out.nodes[n] = shift(*r),
            Item::Group(gi) => {
                let r = shift(*r);
                cx.out.groups[gi] = r;
                let (dx, dy) = (r.x + PAD, r.y + PAD + TITLE);
                move_group(g, gi, cx.out, cx.pieces, (dx, dy));
            }
        }
    }
    stitch(cx, &items, &lg, &origin, &p, at);
    (p.width, p.height)
}

/// Joins this level's part of each edge to the pieces already laid out inside its groups, and
/// finishes the edges that lie wholly in the level.
fn stitch(
    cx: &mut Cx,
    items: &[Item],
    lg: &Graph,
    origin: &[(usize, Way, bool)],
    p: &Placed,
    at: (f32, f32),
) {
    let g = cx.g;
    let shift = |r: Rect| Rect {
        x: r.x + at.0,
        y: r.y + at.1,
        ..r
    };
    for (k, &(ei, way, back)) in origin.iter().enumerate() {
        let mut pts: Vec<(f32, f32)> = p.routes[k]
            .iter()
            .map(|q| (q.0 + at.0, q.1 + at.1))
            .collect();
        let (mut from, mut to) = (lg.edges[k].from, lg.edges[k].to);
        if back {
            pts.reverse();
            std::mem::swap(&mut from, &mut to);
        }
        let e = &g.edges[ei];
        let frame = |item: usize| match items.get(item) {
            Some(Item::Group(gi)) => Some(cx.out.groups[*gi]),
            _ => None,
        };
        let (from_frame, to_frame) = (frame(from), frame(to));
        let mut head = std::mem::take(&mut cx.pieces.out[ei]);
        let mut tail = std::mem::take(&mut cx.pieces.into[ei]);
        if let (Some(f), Some(&first)) = (from_frame, pts.first())
            && !meets(f, g.dir.sideways(), head.last(), first)
        {
            head = vec![border(cx.out.nodes[e.from], first)];
        }
        if let (Some(f), Some(&end)) = (to_frame, pts.last())
            && !meets(f, g.dir.sideways(), tail.first(), end)
        {
            tail = vec![border(cx.out.nodes[e.to], end)];
        }
        match way {
            Way::Leaves => {
                head.extend(pts);
                cx.pieces.out[ei] = head;
            }
            Way::Enters => {
                cx.pieces.into[ei] = pts.into_iter().chain(tail).collect();
            }
            Way::Within => {
                head.extend(pts);
                head.extend(tail);
                cx.out.routes[ei] = head;
                cx.out.labels[ei] = p.labels[k].map(shift);
            }
        }
    }
}

/// The nodes directly in `scope`, then its child groups.
fn items_of(g: &Graph, scope: Option<usize>, depth: usize) -> Vec<Item> {
    let mut items: Vec<Item> = (0..g.nodes.len())
        .filter(|&i| item_of(g, i, scope, depth) == Some(Item::Node(i)))
        .map(Item::Node)
        .collect();
    if depth < DEPTH {
        for (i, gr) in g.groups.iter().enumerate() {
            if gr.parent == scope && Some(i) != scope {
                items.push(Item::Group(i));
            }
        }
    }
    items
}

/// Adds a port to a level's graph and returns its index.
fn port(lg: &mut Graph, last: &mut Vec<bool>, leaving: bool) -> usize {
    lg.nodes.push(Node {
        id: String::new(),
        label: Vec::new(),
        shape: Shape::Circle,
        group: None,
        part: None,
    });
    last.push(leaving);
    lg.nodes.len() - 1
}

/// Whether a piece laid out inside `frame` and ending (or starting) at `inner` joins the outer
/// line at `outer` on the same end of the frame along the ranks; if not (the outer line comes in
/// at the other end), the member is joined straight instead.
fn meets(frame: Rect, sideways: bool, inner: Option<&(f32, f32)>, outer: (f32, f32)) -> bool {
    let half = |p: (f32, f32)| {
        if sideways {
            p.0 > frame.x + frame.w / 2.
        } else {
            p.1 > frame.y + frame.h / 2.
        }
    };
    inner.is_some_and(|&p| half(p) == half(outer))
}

/// Which item of `scope`'s level a node belongs to: itself, or the child group holding it.
fn item_of(g: &Graph, n: usize, scope: Option<usize>, depth: usize) -> Option<Item> {
    let mut gid = g.nodes.get(n)?.group;
    if gid == scope || depth >= DEPTH {
        return scope_contains(g, gid, scope).then_some(Item::Node(n));
    }
    for _ in 0..DEPTH {
        let x = gid?;
        let parent = g.groups.get(x)?.parent;
        if parent == scope {
            return Some(Item::Group(x));
        }
        gid = parent;
    }
    None
}

/// Whether `group` is `scope` or inside it.
fn scope_contains(g: &Graph, group: Option<usize>, scope: Option<usize>) -> bool {
    let mut gid = group;
    for _ in 0..=DEPTH {
        if gid == scope {
            return true;
        }
        gid = gid.and_then(|x| g.groups.get(x)).and_then(|gr| gr.parent);
    }
    scope.is_none()
}

/// Moves everything inside group `gi` (laid out at the origin) by `d`, with the pieces of edges
/// that leave or enter it.
fn move_group(g: &Graph, gi: usize, out: &mut Placed, pieces: &mut Pieces, d: (f32, f32)) {
    let inside = |grp: Option<usize>| {
        let mut x = grp;
        for _ in 0..DEPTH {
            match x {
                Some(v) if v == gi => return true,
                Some(v) => x = g.groups.get(v).and_then(|gr| gr.parent),
                None => return false,
            }
        }
        false
    };
    for (n, r) in g.nodes.iter().zip(out.nodes.iter_mut()) {
        if inside(n.group) {
            r.x += d.0;
            r.y += d.1;
        }
    }
    for (i, r) in out.groups.iter_mut().enumerate() {
        if i != gi && inside(g.groups.get(i).and_then(|gr| gr.parent)) {
            r.x += d.0;
            r.y += d.1;
        }
    }
    for (ei, (e, (route, label))) in g
        .edges
        .iter()
        .zip(out.routes.iter_mut().zip(out.labels.iter_mut()))
        .enumerate()
    {
        let (a, b) = (&g.nodes[e.from], &g.nodes[e.to]);
        let moved = |piece: &mut Vec<(f32, f32)>| {
            for p in piece {
                p.0 += d.0;
                p.1 += d.1;
            }
        };
        if inside(a.group) {
            moved(&mut pieces.out[ei]);
        }
        if inside(b.group) {
            moved(&mut pieces.into[ei]);
        }
        if inside(a.group) && inside(b.group) {
            for p in route.iter_mut() {
                p.0 += d.0;
                p.1 += d.1;
            }
            if let Some(l) = label {
                l.x += d.0;
                l.y += d.1;
            }
        }
    }
}

/// Where the line from the middle of `r` towards `towards` leaves `r`.
fn border(r: Rect, towards: (f32, f32)) -> (f32, f32) {
    let (cx, cy) = (r.x + r.w / 2., r.y + r.h / 2.);
    let (dx, dy) = (towards.0 - cx, towards.1 - cy);
    let tx = if dx.abs() > f32::EPSILON {
        (r.w / 2.) / dx.abs()
    } else {
        f32::MAX
    };
    let ty = if dy.abs() > f32::EPSILON {
        (r.h / 2.) / dy.abs()
    } else {
        f32::MAX
    };
    let t = tx.min(ty).min(1.);
    (cx + dx * t, cy + dy * t)
}

#[cfg(test)]
#[path = "compound_tests.rs"]
mod tests;
