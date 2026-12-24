//! Where one level of a flowchart's boxes and lines go (groups are boxes here; `compound` lays
//! out their insides): a small layered (Sugiyama-style) layout. Cycles are broken by turning
//! back edges round, ranks are longest paths, long edges get bend points one per rank, a few
//! barycentre sweeps cut crossings, and each rank is pulled towards its neighbours without
//! overlapping. Everything is laid out top-down and turned for `LR`/`RL`/`BT` at the end. Sizes
//! come from the caller, who knows the font.

use super::finish::finish;
use super::parse::{Graph, Shape};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Rect {
    #[must_use]
    pub fn right(&self) -> f32 {
        self.x + self.w
    }

    #[must_use]
    pub fn bottom(&self) -> f32 {
        self.y + self.h
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Placed {
    pub nodes: Vec<Rect>,
    /// One per edge of the graph, in its order: points from the source's border to the target's.
    pub routes: Vec<Vec<(f32, f32)>>,
    pub labels: Vec<Option<Rect>>,
    pub groups: Vec<Rect>,
    pub width: f32,
    pub height: f32,
}

const RANK_GAP: f32 = 40.;
const NODE_GAP: f32 = 22.;
pub(super) const PAD: f32 = 12.;
/// Room for a group's title above its members.
pub(super) const TITLE: f32 = 20.;
pub(super) const MARGIN: f32 = 4.;
const SWEEPS: usize = 8;
/// How far a self-loop sticks out of its box.
const LOOP: f32 = 14.;
/// Between a self-loop and its label.
pub(super) const LABEL_GAP: f32 = 4.;

fn f(n: usize) -> f32 {
    u16::try_from(n).map_or(f32::from(u16::MAX), f32::from)
}

struct V {
    w: f32,
    h: f32,
    rank: usize,
    /// Diamonds, circles and hexagons: edges meet at the middle of a side, not spread along it.
    pointy: bool,
    /// Room kept on the right (top-down) for self-loops and their labels.
    reserve: f32,
}

/// `node_sizes` and `label_sizes` are (width, height) as drawn; `label_sizes` has one entry per
/// edge. Nodes marked in `last` go on the last rank. The graph's groups are ignored.
///
/// When an edge between two boxes has a label, every edge spans two ranks and the label is a
/// box of its own in the rank between, so labels are spread apart like boxes are.
#[must_use]
pub(super) fn flat(
    g: &Graph,
    node_sizes: &[(f32, f32)],
    label_sizes: &[Option<(f32, f32)>],
    last: &[bool],
) -> Placed {
    let sideways = g.dir.sideways();
    let turn = |(w, h): (f32, f32)| if sideways { (h, w) } else { (w, h) };
    let mut vs: Vec<V> = g
        .nodes
        .iter()
        .enumerate()
        .map(|(i, n)| {
            let (w, h) = turn(node_sizes.get(i).copied().unwrap_or((40., 24.)));
            V {
                w,
                h,
                rank: 0,
                pointy: matches!(n.shape, Shape::Diamond | Shape::Circle | Shape::Hexagon),
                reserve: 0.,
            }
        })
        .collect();
    for (e, size) in g
        .edges
        .iter()
        .zip(label_sizes.iter().chain(std::iter::repeat(&None)))
    {
        if e.from == e.to
            && let Some(v) = vs.get_mut(e.from)
        {
            let label = size.map_or(0., |s| turn(s).0 + LABEL_GAP);
            v.reserve = v.reserve.max(LOOP + label);
        }
    }
    let n = vs.len();
    let flipped = back_edges(g, n);
    let dag: Vec<(usize, usize)> = g
        .edges
        .iter()
        .zip(&flipped)
        .map(|(e, &b)| if b { (e.to, e.from) } else { (e.from, e.to) })
        .collect();
    rank(&mut vs, &dag);
    let label_of = |i: usize| {
        let e = &g.edges[i];
        (e.from != e.to)
            .then(|| label_sizes.get(i).copied().flatten().map(turn))
            .flatten()
    };
    let spaced = (0..g.edges.len()).any(|i| label_of(i).is_some());
    stretch(&mut vs, spaced, last);
    let chains = bend(&mut vs, &dag, &label_of);
    let ranks = vs.iter().map(|v| v.rank).max().unwrap_or(0) + 1;
    let mut up = vec![Vec::new(); vs.len()];
    let mut down = vec![Vec::new(); vs.len()];
    for c in &chains {
        for w in c.windows(2) {
            down[w[0]].push(w[1]);
            up[w[1]].push(w[0]);
        }
    }
    let mut layers: Vec<Vec<usize>> = vec![Vec::new(); ranks];
    for (i, v) in vs.iter().enumerate() {
        layers[v.rank].push(i);
    }
    order(&mut layers, &up, &down, vs.len());
    let xs = across(&layers, &up, &down, &vs);
    let gap = if spaced { RANK_GAP / 2. } else { RANK_GAP };
    let mut mids = Vec::with_capacity(ranks);
    let mut bands = Vec::with_capacity(ranks);
    let mut y = 0.;
    for layer in &layers {
        let h = layer.iter().map(|&v| vs[v].h).fold(0., f32::max);
        mids.push(y + h / 2.);
        bands.push((y, y + h));
        y += h + gap;
    }
    let rect = |v: usize| Rect {
        x: xs[v] - vs[v].w / 2.,
        y: mids[vs[v].rank] - vs[v].h / 2.,
        w: vs[v].w,
        h: vs[v].h,
    };
    let band = |v: usize| bands[vs[v].rank];
    let mut routes: Vec<Vec<(f32, f32)>> = chains
        .iter()
        .enumerate()
        .map(|(i, c)| route(c, i, &chains, &rect, &band, &xs, &|v| vs[v].pointy))
        .collect();
    for (r, &b) in routes.iter_mut().zip(&flipped) {
        if b {
            r.reverse();
        }
    }
    let placed: Vec<Option<Rect>> = chains
        .iter()
        .enumerate()
        .map(|(i, c)| label_of(i).and(c.get(1)).map(|&v| rect(v)))
        .collect();
    finish(g, n, &rect, routes, &placed, label_sizes, sideways)
}

/// Leaves a rank free between every two for labels when there are any, and moves the nodes
/// marked in `last` past every other.
fn stretch(vs: &mut [V], spaced: bool, last: &[bool]) {
    if spaced {
        for v in vs.iter_mut() {
            v.rank *= 2;
        }
    }
    let pinned = |i: usize| last.get(i).copied().unwrap_or(false);
    let top = (0..vs.len())
        .filter(|&i| !pinned(i))
        .map(|i| vs[i].rank + 1)
        .max()
        .unwrap_or(0);
    for (i, v) in vs.iter_mut().enumerate() {
        if pinned(i) {
            v.rank = v.rank.max(top);
        }
    }
}

/// Chains top to bottom, with a bend point (a zero-size vertex) per rank crossed. A labelled
/// edge's first bend point is its label, as big as the label. A self-loop is a chain of one.
fn bend(
    vs: &mut Vec<V>,
    dag: &[(usize, usize)],
    label_of: &dyn Fn(usize) -> Option<(f32, f32)>,
) -> Vec<Vec<usize>> {
    let mut chains = Vec::with_capacity(dag.len());
    for (i, &(a, b)) in dag.iter().enumerate() {
        let mut c = vec![a];
        if a != b {
            for r in vs[a].rank + 1..vs[b].rank {
                let (w, h) = if r == vs[a].rank + 1 {
                    label_of(i).unwrap_or((0., 0.))
                } else {
                    (0., 0.)
                };
                vs.push(V {
                    w,
                    h,
                    rank: r,
                    pointy: true,
                    reserve: 0.,
                });
                c.push(vs.len() - 1);
            }
            c.push(b);
        }
        chains.push(c);
    }
    chains
}

/// Edges that close a cycle in a depth-first walk from each node in source order.
pub(super) fn back_edges(g: &Graph, n: usize) -> Vec<bool> {
    let mut out_edges = vec![Vec::new(); n];
    for (i, e) in g.edges.iter().enumerate() {
        out_edges[e.from].push(i);
    }
    let mut flipped = vec![false; g.edges.len()];
    let mut state = vec![0u8; n];
    for s in 0..n {
        if state[s] != 0 {
            continue;
        }
        let mut stack = vec![(s, 0usize)];
        state[s] = 1;
        while let Some(top) = stack.last_mut() {
            let v = top.0;
            if let Some(&ei) = out_edges[v].get(top.1) {
                top.1 += 1;
                let to = g.edges[ei].to;
                match state[to] {
                    0 => {
                        state[to] = 1;
                        stack.push((to, 0));
                    }
                    1 => flipped[ei] = to != v,
                    _ => {}
                }
            } else {
                state[v] = 2;
                stack.pop();
            }
        }
    }
    flipped
}

/// Longest path from the sources, in topological order.
fn rank(vs: &mut [V], dag: &[(usize, usize)]) {
    let n = vs.len();
    let mut indeg = vec![0usize; n];
    let mut outs = vec![Vec::new(); n];
    for &(a, b) in dag {
        if a != b {
            indeg[b] += 1;
            outs[a].push(b);
        }
    }
    let mut queue: std::collections::VecDeque<usize> = (0..n).filter(|&v| indeg[v] == 0).collect();
    while let Some(v) = queue.pop_front() {
        for &b in &outs[v] {
            vs[b].rank = vs[b].rank.max(vs[v].rank + 1);
            indeg[b] -= 1;
            if indeg[b] == 0 {
                queue.push_back(b);
            }
        }
    }
}

fn order(layers: &mut [Vec<usize>], up: &[Vec<usize>], down: &[Vec<usize>], count: usize) {
    let mut pos = vec![0.; count];
    for l in layers.iter() {
        for (i, &v) in l.iter().enumerate() {
            pos[v] = f(i);
        }
    }
    let mut best = (crossings(layers, down, &pos), layers.to_vec());
    for sweep in 0..SWEEPS {
        let (rs, nbrs): (Vec<usize>, _) = if sweep % 2 == 0 {
            ((1..layers.len()).collect(), up)
        } else {
            ((0..layers.len().saturating_sub(1)).rev().collect(), down)
        };
        for r in rs {
            arrange(&mut layers[r], nbrs, &mut pos);
        }
        let c = crossings(layers, down, &pos);
        if c < best.0 {
            best = (c, layers.to_vec());
        }
    }
    layers.clone_from_slice(&best.1);
}

/// Sorts one rank by the mean position of each vertex's neighbours (its own position when it has
/// none).
fn arrange(layer: &mut Vec<usize>, nbrs: &[Vec<usize>], pos: &mut [f32]) {
    let key = |v: usize| {
        let ns = &nbrs[v];
        if ns.is_empty() {
            pos[v]
        } else {
            ns.iter().map(|&u| pos[u]).sum::<f32>() / f(ns.len())
        }
    };
    let mut sorted: Vec<(f32, usize)> = layer.iter().map(|&v| (key(v), v)).collect();
    sorted.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    *layer = sorted.into_iter().map(|(_, v)| v).collect();
    for (i, &v) in layer.iter().enumerate() {
        pos[v] = f(i);
    }
}

fn crossings(layers: &[Vec<usize>], down: &[Vec<usize>], pos: &[f32]) -> usize {
    let mut total = 0;
    for l in layers {
        let es: Vec<(f32, f32)> = l
            .iter()
            .flat_map(|&v| down[v].iter().map(move |&u| (pos[v], pos[u])))
            .collect();
        for (i, a) in es.iter().enumerate() {
            total += es[i + 1..]
                .iter()
                .filter(|b| (a.0 - b.0) * (a.1 - b.1) < 0.)
                .count();
        }
    }
    total
}

/// Positions along each rank: packed, then pulled towards the mean of each vertex's neighbours
/// while keeping order and gaps (the mean of a left-packed and a right-packed placement keeps
/// both's gaps).
fn across(layers: &[Vec<usize>], up: &[Vec<usize>], down: &[Vec<usize>], vs: &[V]) -> Vec<f32> {
    let sep = |a: usize, b: usize| vs[a].w / 2. + vs[a].reserve + vs[b].w / 2. + NODE_GAP;
    let mut xs = vec![0.; vs.len()];
    for l in layers {
        let mut x = 0.;
        for (i, &v) in l.iter().enumerate() {
            if i > 0 {
                x += sep(l[i - 1], v);
            }
            xs[v] = x;
        }
    }
    for sweep in 0..SWEEPS {
        let nbrs = if sweep % 2 == 0 { up } else { down };
        for l in layers {
            let want: Vec<f32> = l
                .iter()
                .map(|&v| {
                    let ns = &nbrs[v];
                    if ns.is_empty() {
                        xs[v]
                    } else {
                        ns.iter().map(|&u| xs[u]).sum::<f32>() / f(ns.len())
                    }
                })
                .collect();
            let mut left = want.clone();
            for i in 1..l.len() {
                left[i] = left[i].max(left[i - 1] + sep(l[i - 1], l[i]));
            }
            let mut right = want;
            for i in (0..l.len().saturating_sub(1)).rev() {
                right[i] = right[i].min(right[i + 1] - sep(l[i], l[i + 1]));
            }
            for (i, &v) in l.iter().enumerate() {
                xs[v] = f32::midpoint(left[i], right[i]);
            }
        }
    }
    xs
}

/// The points of chain `i`, top-down: out of the bottom of the first box, through the bend
/// points, into the top of the last. It is straight down beside the boxes of a rank (a `band` from
/// top to bottom) and slants only between ranks, or it would cut the corner of a wide box. Several edges leaving or entering one box spread out.
fn route(
    c: &[usize],
    i: usize,
    chains: &[Vec<usize>],
    rect: &dyn Fn(usize) -> Rect,
    band: &dyn Fn(usize) -> (f32, f32),
    xs: &[f32],
    pointy: &dyn Fn(usize) -> bool,
) -> Vec<(f32, f32)> {
    let first = rect(c[0]);
    if c.len() == 1 {
        let (r, m) = (first.right(), first.y + first.h / 2.);
        return vec![
            (r, m - 6.),
            (r + LOOP, m - 6.),
            (r + LOOP, m + 6.),
            (r, m + 6.),
        ];
    }
    let spread = |v: usize, at_top: bool| -> f32 {
        let mut mine: Vec<(f32, usize)> = chains
            .iter()
            .enumerate()
            .filter(|(_, c)| c.len() > 1)
            .filter_map(|(j, c)| {
                let (end, other) = if at_top {
                    (c[c.len() - 1], c[c.len() - 2])
                } else {
                    (c[0], c[1])
                };
                (end == v).then_some((xs[other], j))
            })
            .collect();
        mine.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        let k = mine.len();
        let at = mine.iter().position(|m| m.1 == i).unwrap_or(0);
        let step = if pointy(v) {
            0.
        } else {
            (rect(v).w / f(k + 1)).min(14.)
        };
        xs[v] + (f(at) - f(k - 1) / 2.) * step
    };
    let last = rect(c[c.len() - 1]);
    let (from, to) = (spread(c[0], false), spread(c[c.len() - 1], true));
    let mut pts = vec![(from, first.bottom()), (from, band(c[0]).1)];
    for &d in &c[1..c.len() - 1] {
        let (top, bottom) = band(d);
        pts.extend([(xs[d], top), (xs[d], bottom)]);
    }
    pts.extend([(to, band(c[c.len() - 1]).0), (to, last.y)]);
    pts.dedup_by(|a, b| (a.0 - b.0).abs() < 0.01 && (a.1 - b.1).abs() < 0.01);
    pts
}
