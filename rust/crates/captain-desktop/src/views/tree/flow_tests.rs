use super::*;
use crate::views::status::Status;

fn item(id: &str, parent: Option<usize>, open: bool) -> Item {
    Item {
        id: id.into(),
        title: id.into(),
        parent,
        status: Status::Todo,
        needs_inside: false,
        progress: None,
        kids: 0,
        open,
        meta: String::new(),
    }
}

/// The main task with a, b, c and d; a opened to a1 and a2.
fn tree() -> Vec<Item> {
    vec![
        item("root", None, false),
        item("a", Some(0), true),
        item("a1", Some(1), false),
        item("a2", Some(1), false),
        item("b", Some(0), false),
        item("c", Some(0), false),
        item("d", Some(0), false),
    ]
}

fn right(r: Rect) -> f32 {
    r.x + r.w
}

fn line(l: &Layout, from: usize, to: usize) -> &Line {
    l.lines
        .iter()
        .find(|x| (x.from, x.to) == (from, to))
        .unwrap()
}

#[test]
fn work_runs_left_to_right_into_the_main_task() {
    // a then b then c; d alone.
    let l = layout(&tree(), &[(1, 4), (4, 5), (2, 3)], Flow::Across, 1200.);
    let b = &l.boxes;
    assert!(right(b[1]) < b[4].x && right(b[4]) < b[5].x && right(b[5]) < b[0].x);
    // What waits for nothing starts now: first column, though nothing hurries it.
    assert!((b[6].middle().0 - b[1].middle().0).abs() < 0.01);
    // c ends the chain, so its line goes to the main task, and d's gets a way past b and c.
    assert!(line(&l, 5, 0).lanes.is_empty());
    // Its own column is as wide as the frame a: first straight out of there.
    assert_eq!(line(&l, 6, 0).lanes.len(), 3);
    assert!((right(line(&l, 6, 0).lanes[0]) - right(b[1])).abs() < 0.01);
    for lane in &line(&l, 6, 0).lanes {
        assert!(!lane.meets(&b[4]) && !lane.meets(&b[5]), "{lane:?}");
    }
}

#[test]
fn an_opened_task_is_a_frame_around_its_parts() {
    let l = layout(&tree(), &[(1, 4), (2, 3)], Flow::Across, 1200.);
    let frame = l.boxes[1];
    for part in [l.boxes[2], l.boxes[3]] {
        assert!(part.x > frame.x && right(part) < right(frame));
        assert!(part.y >= frame.y + HEAD && part.y + part.h < frame.y + frame.h);
    }
    assert!(right(l.boxes[2]) < l.boxes[3].x);
    // In at a1, out at a2.
    assert!(l.lines.iter().any(|x| (x.from, x.to) == (1, 2)));
    assert!(l.lines.iter().any(|x| (x.from, x.to) == (3, 1)));
    assert!(!l.lines.iter().any(|x| (x.from, x.to) == (1, 3)));
}

#[test]
fn nothing_overlaps_and_everything_is_inside() {
    for flow in [Flow::Across, Flow::Down] {
        let l = layout(&tree(), &[(1, 4), (6, 5)], flow, 1200.);
        for (i, a) in l.boxes.iter().enumerate() {
            assert!(a.x >= l.all.x - 0.01 && right(*a) <= right(l.all) + 0.01);
            assert!(a.y >= l.all.y - 0.01 && a.y + a.h <= l.all.y + l.all.h + 0.01);
            for (k, b) in l.boxes.iter().enumerate().skip(i + 1) {
                // A frame holds its own parts.
                assert!(
                    (i, k) == (1, 2) || (i, k) == (1, 3) || !a.meets(b),
                    "{i} {k}"
                );
            }
        }
    }
}

#[test]
fn a_narrow_window_runs_it_top_to_bottom() {
    assert_eq!((Flow::of(700.), Flow::of(701.)), (Flow::Down, Flow::Across));
    let l = layout(&tree(), &[(1, 4)], Flow::Down, 500.);
    let b = &l.boxes;
    assert!(b[1].y + b[1].h < b[4].y && b[4].y + b[4].h < b[0].y);
    // Room for the lines between a frame's title and its first parts.
    assert!(b[2].y >= b[1].y + HEAD + 20.);
}

#[test]
fn bad_data_still_draws() {
    // b and c wait for each other, and one wait is on something that is no part of it.
    let l = layout(&tree(), &[(4, 5), (5, 4), (0, 4)], Flow::Across, 1200.);
    assert_eq!(l.boxes.len(), 7);
    assert!(l.boxes.iter().all(|b| b.w > 0. && b.x.is_finite()));
    let empty = layout(&[], &[], Flow::Across, 1200.);
    assert!(empty.boxes.is_empty() && empty.lines.is_empty());
    let alone = layout(&tree()[..1], &[], Flow::Across, 1200.);
    assert!((alone.all.w - CARD_W).abs() < 0.01 && alone.lines.is_empty());
}
