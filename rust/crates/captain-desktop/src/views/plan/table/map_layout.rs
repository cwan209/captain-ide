//! Where the boxes of the picture of waits stand (`map.rs`): each task in the first column after
//! all it waits for, so tasks of one column can run at once; each group in rows of its own, so its
//! frame never covers a task that is not in it. The layout of Mermaid diagrams
//! (`ui/diagram/compound.rs`) puts a group as one box in one column: then a task stood far right of
//! others it runs beside, and lines tangled at the frames.

use crate::ui::diagram::layout::{Placed, Rect};
use crate::ui::diagram::parse::Graph;

/// Between two columns: room for the arrows.
const GUTTER: f32 = 56.;
/// Between two rows: a line passes there.
const GAP: f32 = 14.;
/// Around the boxes in a frame; its title stands above them.
const PAD: f32 = 9.;
const TITLE: f32 = 22.;
/// How much of a way round a line takes before it runs along one it has nothing to do with.
const SHARED: f32 = 40.;

/// Places `g`, whose arrows make no circle, with a box size for each node.
#[must_use]
pub fn place(g: &Graph, sizes: &[(f32, f32)]) -> Placed {
    let columns = columns(g);
    let count = columns.iter().max().map_or(0, |c| c + 1);
    let height = sizes.iter().map(|s| s.1).fold(0., f32::max);
    let deepest = (0..g.groups.len()).map(|i| depth(g, i)).max().unwrap_or(0);
    let mut left = Vec::with_capacity(count);
    let mut widths = Vec::with_capacity(count);
    let mut x = PAD * f(deepest) + 1.;
    for c in 0..count {
        let w = (0..sizes.len())
            .filter(|&i| columns[i] == c)
            .map(|i| sizes[i].0)
            .fold(0., f32::max);
        left.push(x);
        widths.push(w);
        x += w + GUTTER;
    }
    let mut p = Placing {
        g,
        columns: &columns,
        height,
        tops: vec![0.; g.nodes.len()],
        frames: vec![(0., 0.); g.groups.len()],
        y: 1.,
    };
    p.level(None, 0);
    let bottom = p.y - GAP;
    let (tops, frames) = (p.tops, p.frames);
    let nodes: Vec<Rect> = (0..g.nodes.len())
        .map(|i| Rect {
            x: left[columns[i]],
            y: tops[i],
            w: widths[columns[i]],
            h: height,
        })
        .collect();
    let groups = frames
        .iter()
        .enumerate()
        .map(|(i, &(top, end))| frame(g, i, top, end, &nodes))
        .collect();
    let routes = routes(g, &columns, &nodes, &left, &widths, bottom);
    // Only an arrow that goes round below the last row needs room there.
    let lowest = routes.iter().flatten().map(|p| p.1).fold(bottom, f32::max);
    Placed {
        routes,
        labels: vec![None; g.edges.len()],
        groups,
        width: x - GUTTER + PAD * f(deepest) + 1.,
        height: lowest + 1.,
        nodes,
    }
}

fn f(n: usize) -> f32 {
    f32::from(u16::try_from(n).unwrap_or(u16::MAX))
}

/// The number of steps before each node.
pub(super) fn columns(g: &Graph) -> Vec<usize> {
    let mut out = vec![0; g.nodes.len()];
    // As many rounds as the longest chain; bad data with a circle stops there too.
    for _ in 0..g.nodes.len() {
        let mut moved = false;
        for e in &g.edges {
            if out[e.to] < out[e.from] + 1 && out[e.from] + 1 < g.nodes.len() {
                out[e.to] = out[e.from] + 1;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }
    out
}

/// Frames around a node of group `i`, itself counted.
fn depth(g: &Graph, i: usize) -> usize {
    let mut n = 1;
    let mut at = g.groups[i].parent;
    while let Some(p) = at.filter(|_| n < g.groups.len()) {
        n += 1;
        at = g.groups[p].parent;
    }
    n
}

struct Placing<'a> {
    g: &'a Graph,
    columns: &'a [usize],
    height: f32,
    tops: Vec<f32>,
    /// Top and bottom of each group's frame.
    frames: Vec<(f32, f32)>,
    /// Where the next row starts.
    y: f32,
}

impl Placing<'_> {
    /// The groups in `group`, each in its own rows, then the tasks that are only in `group`.
    fn level(&mut self, group: Option<usize>, deep: usize) {
        for i in 0..self.g.groups.len() {
            // Bad data with a circle must not hang a render.
            if self.g.groups[i].parent != group || deep > self.g.groups.len() {
                continue;
            }
            let top = self.y;
            self.y += TITLE;
            self.level(Some(i), deep + 1);
            self.y += PAD - GAP;
            self.frames[i] = (top, self.y);
            self.y += GAP;
        }
        let mut own: Vec<usize> = (0..self.g.nodes.len())
            .filter(|&i| self.g.nodes[i].group == group)
            .collect();
        own.sort_by_key(|&i| self.columns[i]);
        // The last task of each row so far.
        let mut rows: Vec<usize> = Vec::new();
        let start = self.y;
        for i in own {
            // Beside a task it does not wait for, it would look as if it did.
            let row = rows.iter().position(|&last| {
                self.columns[last] < self.columns[i]
                    && self.g.edges.iter().any(|e| e.from == last && e.to == i)
            });
            let row = if let Some(r) = row {
                rows[r] = i;
                r
            } else {
                rows.push(i);
                rows.len() - 1
            };
            self.tops[i] = start + f(row) * (self.height + GAP);
        }
        self.y = start + f(rows.len()) * (self.height + GAP);
    }
}

/// A group's frame: around its tasks from side to side, a little wider for each frame in it.
fn frame(g: &Graph, i: usize, top: f32, end: f32, nodes: &[Rect]) -> Rect {
    let mut inside = 0;
    let (mut from, mut to) = (f32::MAX, 0f32);
    for (n, r) in g.nodes.iter().zip(nodes) {
        let mut at = n.group;
        let mut steps = 0;
        while let Some(p) = at.filter(|_| steps <= g.groups.len()) {
            if p == i {
                inside = inside.max(steps);
                from = from.min(r.x);
                to = to.max(r.right());
            }
            steps += 1;
            at = g.groups[p].parent;
        }
    }
    let pad = PAD * f(inside + 1);
    Rect {
        x: from - pad,
        y: top,
        w: to - from + 2. * pad,
        h: end - top,
    }
}

/// Each arrow: straight to the next column; further, along a height that is free on the way.
fn routes(
    g: &Graph,
    columns: &[usize],
    nodes: &[Rect],
    left: &[f32],
    widths: &[f32],
    bottom: f32,
) -> Vec<Vec<(f32, f32)>> {
    let mid = |r: &Rect| r.y + r.h / 2.;
    let mut gaps: Vec<f32> = nodes.iter().map(|r| r.y - GAP / 2.).collect();
    gaps.push(bottom + GAP / 2.);
    // The height of each long arrow so far, with its ends.
    let mut taken: Vec<(f32, usize, usize)> = Vec::new();
    let mut out = Vec::with_capacity(g.edges.len());
    for e in &g.edges {
        let (start, end) = (&nodes[e.from], &nodes[e.to]);
        let (from, to) = ((start.right(), mid(start)), (end.x, mid(end)));
        let (first, last) = (columns[e.from], columns[e.to]);
        if last <= first + 1 {
            out.push(vec![from, to]);
            continue;
        }
        let free = |y: f32| {
            !nodes
                .iter()
                .zip(columns)
                .any(|(r, k)| (first + 1..last).contains(k) && y > r.y - 2. && y < r.bottom() + 2.)
        };
        let cost = |y: f32| {
            let others = taken
                .iter()
                .filter(|t| (t.0 - y).abs() < 3. && t.1 != e.from && t.2 != e.to)
                .count();
            (y - from.1).abs() + (y - to.1).abs() + SHARED * f(others)
        };
        let y = [from.1, to.1]
            .into_iter()
            .chain(gaps.iter().copied())
            .filter(|&y| free(y))
            .min_by(|a, b| cost(*a).total_cmp(&cost(*b)))
            .unwrap_or(from.1);
        taken.push((y, e.from, e.to));
        let mut way = vec![
            from,
            (left[first + 1], y),
            (left[last - 1] + widths[last - 1], y),
            to,
        ];
        way.dedup();
        out.push(way);
    }
    out
}

#[cfg(test)]
#[path = "map_layout_tests.rs"]
mod tests;
