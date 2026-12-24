#![allow(clippy::float_cmp)]

use super::*;
use crate::ui::diagram::parse::{Graph, parse};

fn placed(text: &str) -> (Graph, Placed) {
    let g = parse(&format!("flowchart LR\n{text}")).unwrap();
    let p = place(&g, &vec![(100., 30.); g.nodes.len()]);
    (g, p)
}

fn at<'a>(g: &Graph, p: &'a Placed, id: &str) -> &'a Rect {
    &p.nodes[g.nodes.iter().position(|n| n.id == id).unwrap()]
}

/// The book shop of the pictures Luke picked (12/24).
const SHOP: &str = "subgraph one\na\nb\nend\nsubgraph two\nc\nd\nend\na-->b\na-->c\na-->d\na-->e\nb-->f\nc-->g\nd-->g\ne-->g\nf-->g";

#[test]
fn tasks_that_can_run_at_once_share_a_column() {
    let (g, p) = placed(SHOP);
    let x = |id| at(&g, &p, id).x;
    assert!(x("b") == x("c") && x("c") == x("d") && x("d") == x("e"));
    assert!(x("a") < x("b") && x("b") < x("f") && x("f") < x("g"));
}

#[test]
fn boxes_and_frames_do_not_cover_others() {
    let (g, p) = placed(SHOP);
    let apart = |a: &Rect, b: &Rect| {
        a.right() <= b.x || b.right() <= a.x || a.bottom() <= b.y || b.bottom() <= a.y
    };
    for (i, a) in p.nodes.iter().enumerate() {
        assert!(p.nodes[i + 1..].iter().all(|b| apart(a, b)));
        for (k, r) in p.groups.iter().enumerate() {
            if g.nodes[i].group == Some(k) {
                assert!(r.x < a.x && r.y < a.y && r.right() > a.right() && r.bottom() > a.bottom());
            } else {
                assert!(apart(a, r), "{} under frame {k}", g.nodes[i].id);
            }
        }
        assert!(a.right() <= p.width && a.bottom() <= p.height);
    }
    assert!(apart(&p.groups[0], &p.groups[1]));
}

#[test]
fn a_long_arrow_goes_past_the_boxes_on_its_way() {
    let (g, p) = placed("a-->b\nb-->c\nc-->d\na-->x\nx-->d\na-->y\ny-->z\nz-->d");
    for (e, way) in g.edges.iter().zip(&p.routes) {
        for pair in way.windows(2).filter(|w| w[0].1 == w[1].1) {
            let hit = p.nodes.iter().enumerate().any(|(i, r)| {
                i != e.from
                    && i != e.to
                    && pair[0].0 < r.right()
                    && pair[1].0 > r.x
                    && pair[0].1 > r.y
                    && pair[0].1 < r.bottom()
            });
            assert!(!hit, "{e:?} {way:?}");
        }
    }
}

#[test]
fn a_task_stands_only_beside_one_it_waits_for() {
    // z waits for y; x for nothing.
    let (g, p) = placed("x\ny-->z");
    assert_eq!(at(&g, &p, "z").y, at(&g, &p, "y").y);
    assert_ne!(at(&g, &p, "z").y, at(&g, &p, "x").y);
}

#[test]
fn a_circle_ends() {
    let (_, p) = placed("a-->b\nb-->a");
    assert_eq!(p.nodes.len(), 2);
}
