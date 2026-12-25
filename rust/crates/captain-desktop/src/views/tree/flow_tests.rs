use super::*;
use crate::views::status::Status;

fn item(id: &str, parent: Option<usize>) -> Item {
    Item {
        id: id.into(),
        title: id.into(),
        parent,
        status: Status::Todo,
        held: None,
        needs_inside: false,
        progress: None,
        kids: 0,
        open: false,
        meta: String::new(),
    }
}

/// The main task with `n` subtasks, 1 to `n`.
fn wide(n: usize) -> Vec<Item> {
    let kids = (0..n).map(|_| item("k", Some(0)));
    [item("root", None)].into_iter().chain(kids).collect()
}

/// The main task with 1 (opened to 2 and 3), 4, 5 and 6.
fn nested() -> Vec<Item> {
    let parents = [None, Some(0), Some(1), Some(1), Some(0), Some(0), Some(0)];
    parents.into_iter().map(|p| item("i", p)).collect()
}

fn ties(l: &Layout, part: bool) -> Vec<(usize, usize)> {
    let lines = l.lines.iter().filter(|x| (x.tie == Tie::Part) == part);
    lines.map(|x| (x.from, x.to)).collect()
}

fn tie(l: &Layout, from: usize, to: usize) -> Option<Tie> {
    let line = l.lines.iter().find(|x| (x.from, x.to) == (from, to));
    line.map(|x| x.tie)
}

#[test]
fn every_subtask_ties_to_the_main_task_also_in_a_chain() {
    for n in [1, 5, 12] {
        let chain: Vec<_> = (1..n).map(|i| (i, i + 1)).collect();
        for waits in [&chain[..], &[]] {
            let l = layout(&wide(n), waits, Flow::Across);
            let parts: Vec<_> = (1..=n).map(|i| (i, 0)).collect();
            assert_eq!(ties(&l, true), parts);
            // One column beside the main task, which stands at the middle of it.
            for b in &l.boxes[1..] {
                assert!(b.x > l.boxes[0].x + CARD_W && (b.x - l.boxes[1].x).abs() < 0.01);
            }
            assert!((l.boxes[0].middle().1 - l.all.middle().1).abs() < 0.01);
            // A chain reads down the column, parallel work has no arrows.
            assert_eq!(ties(&l, false), waits);
            assert!(waits.iter().all(|w| tie(&l, w.0, w.1) == Some(Tie::Next)));
        }
    }
}

#[test]
fn a_wait_past_other_cards_goes_around_them_each_its_own_way() {
    // 1 and 2 before 3, which is before 5; 4 alone; 1 before 5 says nothing new.
    let waits = [(1, 3), (2, 3), (3, 5), (1, 5)];
    let l = layout(&wide(5), &waits, Flow::Across);
    assert_eq!(ties(&l, false), [(1, 3), (2, 3), (3, 5)]);
    assert_eq!(tie(&l, 1, 3), Some(Tie::Around(OUT)));
    assert_eq!(tie(&l, 2, 3), Some(Tie::Next));
    // Below the first one, so it can take the same way.
    assert_eq!(tie(&l, 3, 5), Some(Tie::Around(OUT)));
    let l = layout(&wide(5), &[(1, 3), (2, 4)], Flow::Across);
    assert_eq!(tie(&l, 2, 4), Some(Tie::Around(OUT + OUT_MORE)));
    // Two that lead to the same one run together.
    let l = layout(&wide(5), &[(1, 5), (2, 5)], Flow::Across);
    assert_eq!(tie(&l, 1, 5), tie(&l, 2, 5));
}

#[test]
fn who_waits_stands_below_and_all_others_keep_the_plans_order() {
    let l = layout(&wide(4), &[(4, 2)], Flow::Across);
    let mut down: Vec<usize> = (1..5).collect();
    down.sort_by(|a, b| l.boxes[*a].y.total_cmp(&l.boxes[*b].y));
    assert_eq!(down, [1, 3, 4, 2]);
}

#[test]
fn nothing_overlaps_and_everything_is_inside() {
    let waits = [(1, 4), (2, 3), (1, 6)];
    for flow in [Flow::Across, Flow::Down] {
        let l = layout(&nested(), &waits, flow);
        for (i, a) in l.boxes.iter().enumerate() {
            assert!(a.x >= l.all.x - 0.01 && a.x + a.w <= l.all.x + l.all.w + 0.01);
            assert!(a.y >= l.all.y - 0.01 && a.y + a.h <= l.all.y + l.all.h + 0.01);
            assert!(l.boxes[i + 1..].iter().all(|b| !a.meets(b)), "{i}");
        }
        // The opened one's parts come after it, the way the tree grows.
        let (task, part) = (l.boxes[1], l.boxes[2]);
        assert!(part.x > task.x && (flow == Flow::Across || part.y > task.y + task.h));
    }
    // In a narrow window the parts of 1 stand between it and 4, and stick out.
    let l = layout(&nested(), &waits, Flow::Down);
    assert_eq!(tie(&l, 1, 4), Some(Tie::Around(OUT + PAST)));
    assert!(l.boxes[0].y < l.boxes[1].y);
}

#[test]
fn a_wait_between_tasks_of_two_parts_runs_from_the_one_to_the_other() {
    // 1 is opened to 2 and 3, 4 to 5 and 6.
    let parents = [None, Some(0), Some(1), Some(1), Some(0), Some(4), Some(4)];
    let items: Vec<Item> = parents.into_iter().map(|p| item("i", p)).collect();
    let l = layout(&items, &[(3, 5), (2, 6)], Flow::Across);
    // Right below it, though in the next part.
    assert_eq!(tie(&l, 3, 5), Some(Tie::Next));
    assert_eq!(tie(&l, 2, 6), Some(Tie::Around(OUT)));
    // Two that lead to different tasks keep apart.
    let l = layout(&items, &[(2, 5), (3, 6)], Flow::Across);
    assert_eq!(tie(&l, 2, 5), Some(Tie::Around(OUT)));
    assert_eq!(tie(&l, 3, 6), Some(Tie::Around(OUT + OUT_MORE)));
    // The part that has the first one stands first.
    let l = layout(&items, &[(5, 2)], Flow::Across);
    assert!(l.boxes[4].y < l.boxes[1].y);
    // From a task beside the parts, past the cards further right, and inside the picture.
    let items = nested();
    for flow in [Flow::Across, Flow::Down] {
        let l = layout(&items, &[(2, 5)], flow);
        let Some(Tie::Around(out)) = tie(&l, 2, 5) else {
            unreachable!("{:?}", l.lines);
        };
        let x = right(&l.boxes[2]).max(right(&l.boxes[5])) + out;
        assert!(l.boxes.iter().all(|b| right(b) < x) && x <= right(&l.all) + 0.01);
    }
}

#[test]
fn many_rows_get_low_cards() {
    let high = |n| layout(&wide(n), &[], Flow::Across).boxes[0].h;
    assert!((high(ROWS) - CARD_H).abs() < 0.01 && (high(ROWS + 1) - CARD_LOW).abs() < 0.01);
}

#[test]
fn bad_data_still_draws() {
    // 4 and 5 wait for each other, and one wait is on something that is no part of it.
    let l = layout(&nested(), &[(4, 5), (5, 4), (0, 4)], Flow::Across);
    assert_eq!(l.boxes.len(), 7);
    assert!(l.boxes.iter().all(|b| b.w > 0. && b.x.is_finite()));
    let empty = layout(&[], &[], Flow::Across);
    assert!(empty.boxes.is_empty() && empty.lines.is_empty());
    let alone = layout(&wide(0), &[], Flow::Across);
    assert!((alone.all.w - CARD_W).abs() < 0.01 && alone.lines.is_empty());
}

#[test]
fn beside_a_plan_the_columns_stay_and_the_cards_get_narrower() {
    // The main task, a group in it, a group in that and a task.
    let items = [
        item("r", None),
        item("a", Some(0)),
        item("b", Some(1)),
        item("c", Some(2)),
    ];
    let at = |width: f32| beside(&items, &[], width);
    let (flow, wide) = at(1200.);
    assert!(flow == Flow::Across && (wide.boxes[0].w - CARD_W).abs() < 0.01);
    let (flow, half) = at(600.);
    assert!(flow == Flow::Across && (half.boxes[0].w - CARD_SLIM).abs() < 0.01);
    assert!(half.boxes[2].x > half.boxes[1].x + CARD_SLIM);
    assert_eq!(at(300.).0, Flow::Down);
}
