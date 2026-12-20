//! Box-and-line layout of a task tree, top-down, with no UI dependency.
//!
//! Leaves sit side by side in depth-first order; a parent is centred over its first and last
//! child. Edges are orthogonal: down from the parent, across at mid-gap, down into the child.

/// The state of a task as the tree diagram shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeState {
    Draft,
    Todo,
    Running,
    /// Waiting on the person (an ask, a failed verify): the only state drawn in red.
    NeedsYou,
    /// Verified and merged: the only state drawn in green.
    Done,
}

/// What colour family a state may use (Luke's rule: red only for "needs you", green only for
/// success, everything else greyscale and shape).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone {
    Neutral,
    NeedsYou,
    Success,
}

impl NodeState {
    #[must_use]
    pub fn tone(self) -> Tone {
        match self {
            Self::NeedsYou => Tone::NeedsYou,
            Self::Done => Tone::Success,
            Self::Draft | Self::Todo | Self::Running => Tone::Neutral,
        }
    }

    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Draft => "草稿",
            Self::Todo => "待办",
            Self::Running => "进行中",
            Self::NeedsYou => "等你",
            Self::Done => "完成",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TreeNode {
    pub id: String,
    pub parent: Option<usize>,
    pub title: String,
    pub state: NodeState,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Metrics {
    pub node_w: f32,
    pub node_h: f32,
    pub h_gap: f32,
    pub v_gap: f32,
    pub margin: f32,
}

impl Default for Metrics {
    fn default() -> Self {
        Self {
            node_w: 168.,
            node_h: 56.,
            h_gap: 24.,
            v_gap: 44.,
            margin: 16.,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Layout {
    /// One box per node, in the same order as the input.
    pub boxes: Vec<Rect>,
    /// One polyline per non-root node, parent to child, as (child index, points).
    pub edges: Vec<(usize, [(f32, f32); 4])>,
    pub width: f32,
    pub height: f32,
}

/// Lays out `nodes`. A parent index must point earlier in the list (parents come first); nodes
/// whose parent breaks that rule are treated as roots, so bad input still draws.
#[must_use]
pub fn layout(nodes: &[TreeNode], m: Metrics) -> Layout {
    let parent = |i: usize| nodes[i].parent.filter(|&p| p < i);
    let mut children = vec![Vec::new(); nodes.len()];
    let mut roots = Vec::new();
    for i in 0..nodes.len() {
        match parent(i) {
            Some(p) => children[p].push(i),
            None => roots.push(i),
        }
    }
    let mut centre = vec![0f32; nodes.len()];
    let mut depth = vec![0usize; nodes.len()];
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
    let boxes: Vec<Rect> = (0..nodes.len())
        .map(|i| Rect {
            x: centre[i] - m.node_w / 2.,
            y: m.margin + level_y(depth[i], m),
            w: m.node_w,
            h: m.node_h,
        })
        .collect();
    let edges = (0..nodes.len())
        .filter_map(|c| {
            let p = parent(c)?;
            let (pb, cb) = (boxes[p], boxes[c]);
            let (px, py) = (pb.x + pb.w / 2., pb.y + pb.h);
            let (cx, cy) = (cb.x + cb.w / 2., cb.y);
            let mid = py + (cy - py) / 2.;
            Some((c, [(px, py), (px, mid), (cx, mid), (cx, cy)]))
        })
        .collect();
    let max_depth = depth.iter().copied().max().unwrap_or(0);
    let leaves = next_leaf.max(1);
    Layout {
        boxes,
        edges,
        width: slot_centre(leaves - 1, m) + m.node_w / 2. + m.margin,
        height: 2. * m.margin + level_y(max_depth, m) + m.node_h,
    }
}

#[allow(clippy::cast_precision_loss)] // slot and depth counts are tiny.
fn slot_centre(slot: usize, m: Metrics) -> f32 {
    m.margin + m.node_w / 2. + slot as f32 * (m.node_w + m.h_gap)
}

#[allow(clippy::cast_precision_loss)]
fn level_y(depth: usize, m: Metrics) -> f32 {
    depth as f32 * (m.node_h + m.v_gap)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn node(id: &str, parent: Option<usize>) -> TreeNode {
        TreeNode {
            id: id.into(),
            parent,
            title: id.into(),
            state: NodeState::Todo,
        }
    }

    #[test]
    fn parents_centre_over_children_and_leaves_never_overlap() {
        let nodes = [
            node("root", None),
            node("a", Some(0)),
            node("b", Some(0)),
            node("a1", Some(1)),
            node("a2", Some(1)),
        ];
        let l = layout(&nodes, Metrics::default());
        let cx = |i: usize| l.boxes[i].x + l.boxes[i].w / 2.;
        assert!((cx(1) - f32::midpoint(cx(3), cx(4))).abs() < 0.01);
        assert!((cx(0) - f32::midpoint(cx(1), cx(2))).abs() < 0.01);
        // a1, a2, b are the three leaves, in that order, without overlap.
        assert!(l.boxes[3].x + l.boxes[3].w <= l.boxes[4].x);
        assert!(l.boxes[4].x + l.boxes[4].w <= l.boxes[2].x);
        assert!(l.boxes[3].y > l.boxes[1].y && l.boxes[1].y > l.boxes[0].y);
        assert_eq!(l.edges.len(), 4);
        for b in &l.boxes {
            assert!(b.x >= 0. && b.x + b.w <= l.width && b.y + b.h <= l.height);
        }
    }

    #[test]
    fn edges_run_from_parent_bottom_to_child_top() {
        let l = layout(&[node("r", None), node("c", Some(0))], Metrics::default());
        let (child, pts) = l.edges[0];
        assert_eq!(child, 1);
        assert!((pts[0].1 - (l.boxes[0].y + l.boxes[0].h)).abs() < 0.01);
        assert!((pts[3].1 - l.boxes[1].y).abs() < 0.01);
        assert!(
            (pts[1].1 - pts[2].1).abs() < 0.01,
            "the middle run is horizontal"
        );
    }

    #[test]
    fn a_forward_parent_is_treated_as_a_root_and_empty_input_draws() {
        let l = layout(&[node("x", Some(1)), node("y", None)], Metrics::default());
        assert!(l.edges.is_empty());
        assert!(l.boxes[0].x + l.boxes[0].w <= l.boxes[1].x);
        let empty = layout(&[], Metrics::default());
        assert!(empty.boxes.is_empty() && empty.width > 0.);
    }

    #[test]
    fn only_needs_you_is_red_and_only_done_is_green() {
        use NodeState::{Done, Draft, NeedsYou, Running, Todo};
        for s in [Draft, Todo, Running] {
            assert_eq!(s.tone(), Tone::Neutral);
        }
        assert_eq!(NeedsYou.tone(), Tone::NeedsYou);
        assert_eq!(Done.tone(), Tone::Success);
    }
}
