//! Lays out a flowchart with groups: each `subgraph` is laid out on its own and then stands in
//! its parent's level as one box of its size, so a group's frame never covers boxes that are not
//! in it. An edge into or out of a group runs to the frame at the outer level and then straight
//! to the member.

use super::layout::{PAD, Placed, Rect, TITLE, flat};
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
    let (w, h) = level(g, None, node_sizes, label_sizes, &mut out, (0., 0.), 0);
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

/// Lays out what sits directly in `scope`, writes it into `out` moved by `at`, and returns the
/// level's size.
fn level(
    g: &Graph,
    scope: Option<usize>,
    sizes: &[(f32, f32)],
    label_sizes: &[Option<(f32, f32)>],
    out: &mut Placed,
    at: (f32, f32),
    depth: usize,
) -> (f32, f32) {
    let mut items: Vec<Item> = Vec::new();
    for i in 0..g.nodes.len() {
        if item_of(g, i, scope, depth) == Some(Item::Node(i)) {
            items.push(Item::Node(i));
        }
    }
    if depth < DEPTH {
        for (i, gr) in g.groups.iter().enumerate() {
            if gr.parent == scope && Some(i) != scope {
                items.push(Item::Group(i));
            }
        }
    }
    let index = |it: Item| items.iter().position(|x| *x == it);
    // Inner levels first, at the origin; they move once their box is placed.
    let mut item_sizes = Vec::with_capacity(items.len());
    for it in &items {
        match *it {
            Item::Node(n) => item_sizes.push(sizes.get(n).copied().unwrap_or((40., 24.))),
            Item::Group(gi) => {
                let (w, h) = level(g, Some(gi), sizes, label_sizes, out, (0., 0.), depth + 1);
                item_sizes.push((w + 2. * PAD, h + 2. * PAD + TITLE));
            }
        }
    }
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
            })
            .collect(),
        edges: Vec::new(),
        groups: Vec::new(),
    };
    let mut origin: Vec<usize> = Vec::new();
    let mut labels = Vec::new();
    for (ei, e) in g.edges.iter().enumerate() {
        let a = item_of(g, e.from, scope, depth).and_then(index);
        let b = item_of(g, e.to, scope, depth).and_then(index);
        let (Some(a), Some(b)) = (a, b) else {
            continue;
        };
        // Within one child group (a self-loop on a member too), the group's own level draws it.
        if a == b && (e.from != e.to || !matches!(items[a], Item::Node(_))) {
            continue;
        }
        lg.edges.push(Edge {
            from: a,
            to: b,
            ..e.clone()
        });
        origin.push(ei);
        labels.push(label_sizes.get(ei).copied().flatten());
    }
    let p = flat(&lg, &item_sizes, &labels, &[]);
    let shift = |r: Rect| Rect {
        x: r.x + at.0,
        y: r.y + at.1,
        ..r
    };
    for (it, r) in items.iter().zip(&p.nodes) {
        match *it {
            Item::Node(n) => out.nodes[n] = shift(*r),
            Item::Group(gi) => {
                let r = shift(*r);
                out.groups[gi] = r;
                let (dx, dy) = (r.x + PAD, r.y + PAD + TITLE);
                move_group(g, gi, out, (dx, dy));
            }
        }
    }
    for (k, &ei) in origin.iter().enumerate() {
        let mut pts: Vec<(f32, f32)> = p.routes[k]
            .iter()
            .map(|q| (q.0 + at.0, q.1 + at.1))
            .collect();
        let e = &g.edges[ei];
        if let (Some(Item::Group(_)), Some(first)) = (items.get(lg.edges[k].from), pts.first()) {
            pts.insert(0, border(out.nodes[e.from], *first));
        }
        if let (Some(Item::Group(_)), Some(last)) = (items.get(lg.edges[k].to), pts.last()) {
            let end = border(out.nodes[e.to], *last);
            pts.push(end);
        }
        out.routes[ei] = pts;
        out.labels[ei] = p.labels[k].map(shift);
    }
    (p.width, p.height)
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

/// Moves everything inside group `gi` (laid out at the origin) by `d`.
fn move_group(g: &Graph, gi: usize, out: &mut Placed, d: (f32, f32)) {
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
    for (e, (route, label)) in g
        .edges
        .iter()
        .zip(out.routes.iter_mut().zip(out.labels.iter_mut()))
    {
        let (a, b) = (&g.nodes[e.from], &g.nodes[e.to]);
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
