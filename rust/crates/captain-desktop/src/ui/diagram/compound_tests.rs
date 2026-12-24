use super::*;
use crate::ui::diagram::layout::{Placed, Rect, TITLE};
use crate::ui::diagram::parse::parse;

fn place(src: &str) -> (Graph, Placed) {
    place_sized(src, &|_| (80., 30.))
}

fn place_sized(src: &str, size: &dyn Fn(&str) -> (f32, f32)) -> (Graph, Placed) {
    let g = parse(src).unwrap();
    let sizes: Vec<_> = g.nodes.iter().map(|n| size(&n.id)).collect();
    let labels: Vec<_> = g
        .edges
        .iter()
        .map(|e| e.label.as_ref().map(|_| (40., 16.)))
        .collect();
    let p = layout(&g, &sizes, &labels);
    (g, p)
}

fn overlaps(a: &Rect, b: &Rect) -> bool {
    a.x < b.right() && b.x < a.right() && a.y < b.bottom() && b.y < a.bottom()
}

fn assert_no_overlap(p: &Placed) {
    for (i, a) in p.nodes.iter().enumerate() {
        for b in &p.nodes[i + 1..] {
            assert!(!overlaps(a, b), "{a:?} overlaps {b:?}");
        }
    }
}

fn inside(p: &Placed) {
    for r in p
        .nodes
        .iter()
        .chain(&p.groups)
        .chain(p.labels.iter().flatten())
    {
        assert!(r.x >= 0. && r.y >= 0., "{r:?} starts outside");
        assert!(
            r.right() <= p.width && r.bottom() <= p.height,
            "{r:?} ends outside"
        );
    }
    for &(x, y) in p.routes.iter().flatten() {
        assert!((0. ..=p.width).contains(&x) && (0. ..=p.height).contains(&y));
    }
}

#[test]
fn top_down_ranks_follow_edges() {
    let (_, p) = place("flowchart TD\na --> b --> c\na --> c");
    assert!(p.nodes[0].bottom() < p.nodes[1].y);
    assert!(p.nodes[1].bottom() < p.nodes[2].y);
    // The long edge a→c goes straight down past b.
    let r = &p.routes[2];
    assert!(r.len() == 4 && (r[1].0 - r[2].0).abs() < 0.01, "{r:?}");
    assert_no_overlap(&p);
    inside(&p);
}

#[test]
fn routes_start_at_the_source_and_end_at_the_target() {
    let (g, p) = place("flowchart TD\na --> b\na --> c\nb --> d\nc --> d");
    for (e, r) in g.edges.iter().zip(&p.routes) {
        let (s, t) = (p.nodes[e.from], p.nodes[e.to]);
        let (first, last) = (r[0], r[r.len() - 1]);
        assert!((first.1 - s.bottom()).abs() < 0.01);
        assert!(first.0 >= s.x && first.0 <= s.right());
        assert!((last.1 - t.y).abs() < 0.01);
        assert!(last.0 >= t.x && last.0 <= t.right());
    }
}

#[test]
fn left_right_runs_sideways_and_right_left_mirrors() {
    let (_, lr) = place("flowchart LR\na --> b --> c");
    assert!(lr.nodes[0].right() < lr.nodes[1].x && lr.nodes[1].right() < lr.nodes[2].x);
    assert!((lr.nodes[0].y - lr.nodes[2].y).abs() < 0.01);
    let (_, rl) = place("flowchart RL\na --> b --> c");
    assert!(rl.nodes[2].right() < rl.nodes[1].x && rl.nodes[1].right() < rl.nodes[0].x);
    let (_, bt) = place("flowchart BT\na --> b");
    assert!(bt.nodes[1].bottom() < bt.nodes[0].y);
    // Arrows still point at the target: the route ends on b's border.
    let end = bt.routes[0][bt.routes[0].len() - 1];
    assert!((end.1 - bt.nodes[1].bottom()).abs() < 0.01);
    inside(&rl);
    inside(&bt);
}

#[test]
fn cycles_still_lay_out_with_arrows_the_right_way() {
    let (g, p) = place("flowchart TD\na --> b --> c --> a\nc --> c");
    assert_no_overlap(&p);
    inside(&p);
    let back = &p.routes[2];
    let (c, a) = (p.nodes[g.edges[2].from], p.nodes[g.edges[2].to]);
    assert!((back[0].1 - c.y).abs() < 0.01 || (back[0].1 - c.bottom()).abs() < 0.01);
    let end = back[back.len() - 1];
    assert!(end.0 >= a.x && end.0 <= a.right());
    // The self-loop is a small hook on c's right side.
    assert_eq!(p.routes[3].len(), 4);
    assert!(p.routes[3].iter().all(|pt| pt.0 >= c.right() - 0.01));
}

#[test]
fn barycentre_sweeps_remove_avoidable_crossings() {
    // Source order puts x before y although x's parent is on the right.
    let (_, placed) = place("flowchart TD\na & b\nb --> x\na --> y");
    let n = &placed.nodes;
    assert_eq!(n[0].x < n[1].x, n[3].x < n[2].x);
}

#[test]
fn group_members_stay_together_inside_their_frame() {
    let (g, p) = place("flowchart TD\nsrc --> a & o & b\nsubgraph G [组]\na\nb\nend\n");
    let frame = p.groups[0];
    for (n, r) in g.nodes.iter().zip(&p.nodes) {
        let within = r.x >= frame.x && r.right() <= frame.right() && r.y >= frame.y + TITLE;
        assert_eq!(n.group == Some(0), within, "{} {r:?} vs {frame:?}", n.id);
    }
    inside(&p);
}

#[test]
fn nested_groups_frame_their_children() {
    let (_, p) = place("flowchart TD\nsubgraph outer\na\nsubgraph inner\nb\nend\nend\na --> b");
    let (o, i) = (p.groups[0], p.groups[1]);
    assert!(o.x < i.x && o.y < i.y && o.right() > i.right() && o.bottom() > i.bottom());
}

#[test]
fn edge_labels_sit_between_their_ends_without_covering_boxes() {
    let (_, p) = place("flowchart TD\na -->|是| b\na -->|否| c");
    for l in p.labels.iter().flatten() {
        assert!(p.nodes.iter().all(|n| !overlaps(n, l)), "{l:?}");
    }
    assert_eq!(p.labels.iter().flatten().count(), 2);
}

#[test]
fn the_screenshot_plan_lays_out_cleanly() {
    let (_, p) = place(
        "flowchart LR\nstore[存储层] --> ring[哈希环] & server[HTTP 服务]\nring --> cluster[集群路由/副本]\nserver --> cluster --> member[成员管理] --> cli[kvctl + e2e + README]\n",
    );
    assert_no_overlap(&p);
    inside(&p);
    assert!(p.width > p.height);
}

#[test]
fn frames_never_cover_boxes_outside_them() {
    let (g, p) = place(
        "flowchart TD\ncli --> any\nany --> b & c\nsubgraph node [每个节点]\nstore\nring\nserver\nend\nb --> store\nc --> ring\n",
    );
    let frame = p.groups[0];
    for (n, r) in g.nodes.iter().zip(&p.nodes) {
        assert_eq!(n.group == Some(0), overlaps(&frame, r), "{} {r:?}", n.id);
    }
    // Edges into the group end on the member, not on the frame.
    let into = &p.routes[3];
    let store = p.nodes[4];
    let end = into[into.len() - 1];
    assert!(end.0 >= store.x - 0.01 && end.0 <= store.right() + 0.01);
    assert!(end.1 >= store.y - 0.01 && end.1 <= store.bottom() + 0.01);
    inside(&p);
}

#[test]
fn a_labelled_self_loop_keeps_clear_of_its_neighbours() {
    for dir in ["TD", "LR", "RL", "BT"] {
        let (_, p) = place(&format!(
            "flowchart {dir}\nsrc --> http & member\nhttp -->|转发到归属节点| http\nsubgraph node [每个节点]\nhttp\nmember\nend\n"
        ));
        let label = p.labels[2].expect("the loop's label is placed");
        for (i, n) in p.nodes.iter().enumerate() {
            assert!(
                !overlaps(n, &label),
                "{dir}: label {label:?} covers box {i} {n:?}"
            );
        }
        let frame = p.groups[0];
        assert!(
            label.x >= frame.x
                && label.right() <= frame.right()
                && label.bottom() <= frame.bottom(),
            "{dir}: label {label:?} leaves the frame {frame:?}"
        );
        // The loop itself stays out of the neighbour's box.
        let member = p.nodes[2];
        for &(x, y) in &p.routes[2] {
            assert!(
                !(x > member.x && x < member.right() && y > member.y && y < member.bottom()),
                "{dir}: loop point {x},{y} inside {member:?}"
            );
        }
    }
}

/// Whether the segment a–b runs through the inside of `r` (its border does not count).
fn crosses(r: &Rect, from: (f32, f32), to: (f32, f32)) -> bool {
    let (left, top, right, bottom) = (r.x + 1., r.y + 1., r.right() - 1., r.bottom() - 1.);
    (0..=40u8).any(|step| {
        let t = f32::from(step) / 40.;
        let (px, py) = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
        px > left && px < right && py > top && py < bottom
    })
}

fn assert_lines_miss_other_boxes(g: &Graph, p: &Placed) {
    for (ei, (e, r)) in g.edges.iter().zip(&p.routes).enumerate() {
        for (n, b) in p.nodes.iter().enumerate() {
            if n == e.from || n == e.to {
                continue;
            }
            for w in r.windows(2) {
                assert!(
                    !crosses(b, w[0], w[1]),
                    "edge {ei} runs through {} {b:?}: {r:?}",
                    g.nodes[n].id
                );
            }
        }
    }
}

#[test]
fn a_line_leaving_a_group_goes_round_the_boxes_in_it() {
    for dir in ["LR", "TD", "RL", "BT"] {
        let (g, p) = place(&format!(
            "flowchart {dir}\ncli --> DL\nsubgraph dld\nsubgraph core\nDL[分片下载器] --> V[校验器] -->|校验结果| R[结果]\nend\nend\nDL -->|Range GET| SRV[源站]\nSRV --> R\n"
        ));
        assert_lines_miss_other_boxes(&g, &p);
        assert_no_overlap(&p);
        inside(&p);
        // Still ends on the members, not on the frames.
        let (into, r) = (&p.routes[4], p.nodes[3]);
        let end = into[into.len() - 1];
        assert!(end.0 >= r.x - 0.01 && end.0 <= r.right() + 0.01, "{dir}");
        assert!(end.1 >= r.y - 0.01 && end.1 <= r.bottom() + 0.01, "{dir}");
    }
}

#[test]
fn labels_of_edges_between_the_same_ranks_never_overlap() {
    for dir in ["TD", "LR"] {
        let (g, p) = place(&format!(
            "flowchart {dir}\na[待下载] -->|分片入队| b[下载中]\nb -->|失败重排| a\nb -->|全部完成| c[校验]\nb -->|暂停| d[已暂停]\nb -->|取消| e[已取消]\n"
        ));
        let labels: Vec<Rect> = p.labels.iter().flatten().copied().collect();
        assert_eq!(labels.len(), 5);
        for (i, a) in labels.iter().enumerate() {
            for b in &labels[i + 1..] {
                assert!(!overlaps(a, b), "{dir}: {a:?} overlaps {b:?}");
            }
            assert!(p.nodes.iter().all(|n| !overlaps(n, a)), "{dir}: {a:?}");
        }
        assert_lines_miss_other_boxes(&g, &p);
        inside(&p);
    }
}

#[test]
fn a_long_line_turns_only_between_ranks() {
    for dir in ["TD", "LR", "RL", "BT"] {
        let src = format!(
            "flowchart {dir}\nA --> B\nB -->|yes| C\nB -->|no| F\nC --> D\nD -->|passed| G\nD -->|failed| F\nA -->|nothing| F\nC --> H\nB -->|again| D\n"
        );
        let large = if matches!(dir, "TD" | "BT") {
            (400., 40.)
        } else {
            (80., 200.)
        };
        let (g, p) = place_sized(&src, &|id| if id == "C" { large } else { (80., 30.) });
        assert_lines_miss_other_boxes(&g, &p);
        assert_no_overlap(&p);
        inside(&p);
    }
}
