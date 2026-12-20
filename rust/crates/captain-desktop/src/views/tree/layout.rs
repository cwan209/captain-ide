//! Where the boxes and lines of the tree diagram go, top-down, in content pixels (scale 1; the
//! viewport zooms). Leaves sit side by side in depth-first order and a parent is centred over its
//! first and last child, as in G0-b's demo. Parent→child lines are orthogonal: down from the
//! parent, across at mid-gap, down into the child. A dependency runs from the blocker's side to
//! the blocked box's side, so it never hides under a tree line.

use super::model::Item;
use super::viewport::Rect;

/// Box and gap sizes. [`Metrics::full`] is the page; [`Metrics::compact`] the piece embedded in
/// the task page and home, where only the shape and a short title fit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub node_w: f32,
    pub node_h: f32,
    pub h_gap: f32,
    pub v_gap: f32,
    pub margin: f32,
}

impl Metrics {
    #[must_use]
    pub const fn full() -> Self {
        Self {
            node_w: 184.,
            node_h: 64.,
            h_gap: 24.,
            v_gap: 44.,
            margin: 16.,
        }
    }

    #[must_use]
    pub const fn compact() -> Self {
        Self {
            node_w: 120.,
            node_h: 28.,
            h_gap: 12.,
            v_gap: 20.,
            margin: 8.,
        }
    }
}

impl Default for Metrics {
    fn default() -> Self {
        Self::full()
    }
}

/// A polyline in content pixels.
pub type Line = [(f32, f32); 4];

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Layout {
    /// One box per item, in the items' order.
    pub boxes: Vec<Rect>,
    /// Parent→child lines, as (child index, points).
    pub edges: Vec<(usize, Line)>,
    /// Dependency lines, as (blocker, blocked, points); the arrow head sits on the last point.
    pub deps: Vec<(usize, usize, Line)>,
    pub width: f32,
    pub height: f32,
}

impl Layout {
    #[must_use]
    pub fn size(&self) -> (f32, f32) {
        (self.width, self.height)
    }

    /// Parent indices and depths in the boxes' order, as [`super::nav::step`] takes them.
    #[must_use]
    pub fn shape(items: &[Item]) -> (Vec<Option<usize>>, Vec<usize>) {
        (
            items.iter().map(|i| i.parent).collect(),
            items.iter().map(|i| i.depth).collect(),
        )
    }
}

/// Lays out `items` (depth-first, parents first, as [`super::model::items`] gives them) and the
/// `deps` between them (blocker, blocked indices).
#[must_use]
pub fn layout(items: &[Item], deps: &[(usize, usize)], m: Metrics) -> Layout {
    let parent = |i: usize| items.get(i).and_then(|x| x.parent).filter(|&p| p < i);
    let mut children = vec![Vec::new(); items.len()];
    let mut roots = Vec::new();
    for i in 0..items.len() {
        match parent(i) {
            Some(p) => children[p].push(i),
            None => roots.push(i),
        }
    }
    let mut centre = vec![0f32; items.len()];
    let mut depth = vec![0usize; items.len()];
    let mut next_leaf = 0usize;
    // Iterative post-order so a deep tree cannot overflow the stack.
    let mut stack: Vec<(usize, bool)> = roots.iter().rev().map(|&r| (r, false)).collect();
    while let Some((i, expanded)) = stack.pop() {
        if expanded || children[i].is_empty() {
            centre[i] = if let (Some(&a), Some(&b)) = (children[i].first(), children[i].last()) {
                f32::midpoint(centre[a], centre[b])
            } else {
                next_leaf += 1;
                slot_centre(next_leaf - 1, m)
            };
            continue;
        }
        stack.push((i, true));
        for &c in children[i].iter().rev() {
            depth[c] = depth[i] + 1;
            stack.push((c, false));
        }
    }
    let boxes: Vec<Rect> = (0..items.len())
        .map(|i| Rect {
            x: centre[i] - m.node_w / 2.,
            y: m.margin + level_y(depth[i], m),
            w: m.node_w,
            h: m.node_h,
        })
        .collect();
    let edges = (0..items.len())
        .filter_map(|c| {
            let (pb, cb) = (boxes[parent(c)?], boxes[c]);
            let (px, py) = (pb.x + pb.w / 2., pb.y + pb.h);
            let (cx, cy) = (cb.x + cb.w / 2., cb.y);
            let mid = py + (cy - py) / 2.;
            Some((c, [(px, py), (px, mid), (cx, mid), (cx, cy)]))
        })
        .collect();
    let deps = deps
        .iter()
        .filter_map(|&(a, b)| Some((a, b, dep_line(*boxes.get(a)?, *boxes.get(b)?))))
        .collect();
    let max_depth = depth.iter().copied().max().unwrap_or(0);
    let leaves = next_leaf.max(1);
    Layout {
        boxes,
        edges,
        deps,
        width: slot_centre(leaves - 1, m) + m.node_w / 2. + m.margin,
        height: 2. * m.margin + level_y(max_depth, m) + m.node_h,
    }
}

/// From the blocker's side facing the blocked box to the blocked box's near side, at a third of
/// each box's height so it misses the tree lines (which leave and enter at the middle).
fn dep_line(a: Rect, b: Rect) -> Line {
    let right = b.x + b.w / 2. >= a.x + a.w / 2.;
    let (ax, bx) = if right {
        (a.x + a.w, b.x)
    } else {
        (a.x, b.x + b.w)
    };
    let (ay, by) = (a.y + a.h / 3., b.y + b.h / 3.);
    let mid = f32::midpoint(ax, bx);
    [(ax, ay), (mid, ay), (mid, by), (bx, by)]
}

#[allow(clippy::cast_precision_loss)] // slot and depth counts are far below f32's exact range.
fn slot_centre(slot: usize, m: Metrics) -> f32 {
    m.margin + m.node_w / 2. + slot as f32 * (m.node_w + m.h_gap)
}

#[allow(clippy::cast_precision_loss)]
fn level_y(depth: usize, m: Metrics) -> f32 {
    depth as f32 * (m.node_h + m.v_gap)
}

#[cfg(test)]
#[path = "layout_tests.rs"]
mod tests;
