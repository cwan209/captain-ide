//! Where the boxes of the picture of waits stand (`map.rs`): each task in the first column after
//! all it waits for, so tasks of one column can run at once; a group and what waits for all of it
//! side by side, everything else in rows of its own, so no frame covers a task that is not in it. The layout of Mermaid diagrams
//! (`ui/diagram/compound.rs`) puts a group as one box in one column: then a task stood far right of
//! others it runs beside, and lines tangled at the frames.

use crate::ui::diagram::layout::{Placed, Rect};
use crate::ui::diagram::parse::{Edge, Graph};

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
    let groups: Vec<Rect> = frames
        .iter()
        .enumerate()
        .map(|(i, &(top, end))| frame(g, i, top, end, &nodes))
        .collect();
    let routes = routes(g, &columns, (&nodes, &groups), &left, &widths, bottom);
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

/// A task, or a group with all in it, as one thing to place.
struct Item {
    group: Option<usize>,
    nodes: Vec<usize>,
    /// Its first and last column.
    from: usize,
    to: usize,
}

impl Placing<'_> {
    fn item(&self, group: Option<usize>, nodes: Vec<usize>) -> Option<Item> {
        let columns = || nodes.iter().map(|&n| self.columns[n]);
        let (from, to) = (columns().min()?, columns().max()?);
        Some(Item {
            group,
            nodes,
            from,
            to,
        })
    }

    /// What stands right in `group`: from left to right, then in the order of the plan.
    fn items(&self, group: Option<usize>) -> Vec<Item> {
        let own = (0..self.g.nodes.len())
            .filter(|&i| self.g.nodes[i].group == group)
            .filter_map(|i| self.item(None, vec![i]));
        let groups = (0..self.g.groups.len())
            .filter(|&i| self.g.groups[i].parent == group)
            .filter_map(|i| self.item(Some(i), members(self.g, i)));
        let mut all: Vec<Item> = own.chain(groups).collect();
        all.sort_by_key(|i| (i.from, i.nodes.first().copied()));
        all
    }

    /// Places what is in `group`. A thing stands beside the one it waits for, else in a row of its
    /// own: beside one it does not wait for, it would look as if it did.
    fn level(&mut self, group: Option<usize>, deep: usize) {
        // Bad data with a circle must not hang a render.
        if deep > self.g.groups.len() {
            return;
        }
        let mut rows: Vec<Vec<Item>> = Vec::new();
        for item in self.items(group) {
            let beside = rows.iter().position(|row| {
                row.last().is_some_and(|last| {
                    last.to < item.from
                        && (self.g.edges.iter())
                            .any(|e| last.nodes.contains(&e.from) && item.nodes.contains(&e.to))
                })
            });
            match beside {
                Some(r) => rows[r].push(item),
                None => rows.push(vec![item]),
            }
        }
        for row in rows {
            let top = self.y;
            let mut heights = Vec::with_capacity(row.len());
            for item in &row {
                self.y = top;
                if let Some(g) = item.group {
                    self.y += TITLE;
                    self.level(Some(g), deep + 1);
                    self.y += PAD - GAP;
                    self.frames[g] = (top, self.y);
                } else {
                    for &n in &item.nodes {
                        self.tops[n] = top;
                    }
                    self.y += self.height;
                }
                heights.push(self.y - top);
            }
            let tallest = heights.iter().copied().fold(0., f32::max);
            for (item, h) in row.iter().zip(heights) {
                self.lower(item, (tallest - h) / 2.);
            }
            self.y = top + tallest + GAP;
        }
    }

    fn lower(&mut self, item: &Item, by: f32) {
        for &n in &item.nodes {
            self.tops[n] += by;
        }
        for g in 0..self.g.groups.len() {
            if item
                .group
                .is_some_and(|i| i == g || within(self.g, Some(g), i))
            {
                self.frames[g].0 += by;
                self.frames[g].1 += by;
            }
        }
    }
}

/// Whether `group` is `i` or in it.
fn within(g: &Graph, group: Option<usize>, i: usize) -> bool {
    let mut at = group;
    // Bad data with a circle must not hang a render.
    for _ in 0..=g.groups.len() {
        match at {
            Some(p) if p == i => return true,
            Some(p) => at = g.groups[p].parent,
            None => return false,
        }
    }
    false
}

fn members(g: &Graph, i: usize) -> Vec<usize> {
    let all = g.nodes.iter().enumerate();
    all.filter(|(_, n)| within(g, n.group, i))
        .map(|(n, _)| n)
        .collect()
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

/// The frame at which the arrow between `inner`, a task in a group, and `outer`, one outside it,
/// ends: the widest group all of whose first (or, `leaving`, last) tasks have that same arrow. One
/// arrow to the frame then says what one to each of them would (Luke 12/25: diagrams have to be
/// quick to take in).
fn port(g: &Graph, inner: usize, outer: usize, leaving: bool) -> Option<usize> {
    let ends = |e: &Edge| {
        if leaving {
            (e.from, e.to)
        } else {
            (e.to, e.from)
        }
    };
    (0..g.groups.len())
        .filter(|&i| within(g, g.nodes[inner].group, i) && !within(g, g.nodes[outer].group, i))
        .filter_map(|i| {
            let all = members(g, i);
            // Nothing in the group comes before these (after them, `leaving`).
            let mut edge = all.iter().filter(|&&n| {
                let further = |e: &Edge| ends(e).0 == n && all.contains(&ends(e).1);
                !g.edges.iter().any(further)
            });
            let (count, same) = (edge.clone().count(), |n: &usize| {
                g.edges.iter().any(|e| ends(e) == (*n, outer))
            });
            (count > 1 && edge.all(same)).then_some((all.len(), i))
        })
        .max()
        .map(|(_, i)| i)
}

/// Each arrow: straight to the next column; further, along a height that is free on the way.
fn routes(
    g: &Graph,
    columns: &[usize],
    (nodes, frames): (&[Rect], &[Rect]),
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
        let (out_of, into) = (port(g, e.from, e.to, true), port(g, e.to, e.from, false));
        let start = out_of.map_or(&nodes[e.from], |i| &frames[i]);
        let end = into.map_or(&nodes[e.to], |i| &frames[i]);
        let (from, to) = ((start.right(), mid(start)), (end.x, mid(end)));
        let of = |i: usize| members(g, i).into_iter().map(|n| columns[n]);
        let first = out_of.and_then(|i| of(i).max()).unwrap_or(columns[e.from]);
        let last = into.and_then(|i| of(i).min()).unwrap_or(columns[e.to]);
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
