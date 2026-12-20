use super::*;
use crate::views::status::Status;

fn item(id: &str, parent: Option<usize>, depth: usize) -> Item {
    Item {
        id: id.into(),
        title: id.into(),
        parent,
        depth,
        status: Status::Todo,
        progress: None,
        folded: 0,
        meta: String::new(),
    }
}

// root over a, b; a over a1, a2.
fn tree() -> Vec<Item> {
    vec![
        item("root", None, 0),
        item("a", Some(0), 1),
        item("a1", Some(1), 2),
        item("a2", Some(1), 2),
        item("b", Some(0), 1),
    ]
}

#[test]
fn parents_centre_over_children_and_leaves_never_overlap() {
    let l = layout(&tree(), &[], Metrics::full());
    let cx = |i: usize| l.boxes[i].x + l.boxes[i].w / 2.;
    assert!((cx(1) - f32::midpoint(cx(2), cx(3))).abs() < 0.01);
    assert!((cx(0) - f32::midpoint(cx(1), cx(4))).abs() < 0.01);
    // a1, a2, b are the leaves, left to right, apart.
    assert!(l.boxes[2].x + l.boxes[2].w <= l.boxes[3].x);
    assert!(l.boxes[3].x + l.boxes[3].w <= l.boxes[4].x);
    assert!(l.boxes[2].y > l.boxes[1].y && l.boxes[1].y > l.boxes[0].y);
    assert_eq!(l.edges.len(), 4);
    for b in &l.boxes {
        assert!(b.x >= 0. && b.x + b.w <= l.width && b.y + b.h <= l.height);
    }
}

#[test]
fn tree_lines_run_from_parent_bottom_to_child_top() {
    let l = layout(&tree(), &[], Metrics::full());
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
fn a_dependency_runs_between_facing_sides() {
    // a2 waits on a1 (left of it), and a1 on b (right of it).
    let l = layout(&tree(), &[(2, 3), (4, 2)], Metrics::full());
    let (a, b, pts) = l.deps[0];
    assert_eq!((a, b), (2, 3));
    assert!((pts[0].0 - (l.boxes[2].x + l.boxes[2].w)).abs() < 0.01);
    assert!((pts[3].0 - l.boxes[3].x).abs() < 0.01);
    let (_, _, back) = l.deps[1];
    assert!((back[0].0 - l.boxes[4].x).abs() < 0.01);
    assert!((back[3].0 - (l.boxes[2].x + l.boxes[2].w)).abs() < 0.01);
    // A dependency on an index that isn't there is dropped, not drawn to the origin.
    assert!(layout(&tree(), &[(0, 9)], Metrics::full()).deps.is_empty());
}

#[test]
fn compact_is_smaller_and_bad_input_still_draws() {
    let full = layout(&tree(), &[], Metrics::full());
    let small = layout(&tree(), &[], Metrics::compact());
    assert!(small.width < full.width && small.height < full.height);
    // A parent index that points forward is treated as a root.
    let l = layout(
        &[item("x", Some(1), 1), item("y", None, 0)],
        &[],
        Metrics::full(),
    );
    assert!(l.edges.is_empty());
    assert!(l.boxes[0].x + l.boxes[0].w <= l.boxes[1].x);
    let empty = layout(&[], &[], Metrics::full());
    assert!(empty.boxes.is_empty() && empty.width > 0.);
    let (parents, depths) = Layout::shape(&tree());
    assert_eq!(parents[3], Some(1));
    assert_eq!(depths[3], 2);
}
