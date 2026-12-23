use serde_json::json;

use super::super::ops::tests::{all_valid, three};
use super::super::shape::merge;
use super::*;

fn waits(first: &str, waiting: &str) -> Dep {
    Dep {
        blocker_id: first.into(),
        blocked_id: waiting.into(),
    }
}

#[test]
fn taking_out_the_middle_step_keeps_the_order_of_the_others() {
    let mut d = three();
    let e = take_out(&d, &d.nodes[2]);
    all_valid(&e);
    let m: Vec<&str> = e.steps.iter().map(|s| s.call.method).collect();
    assert_eq!(m, ["task.addDep", "task.delete"]);
    assert_eq!(
        e.steps[0].call.params,
        json!({"blockerId": "t_000a", "blockedId": "t_000c"})
    );
    assert!(e.steps[1].call.confirmed && e.ask.is_none());
    assert!(take_out_question(&d, &d.nodes[2]).ends_with("不能恢复。「三」改为等「一」做完。"));

    // Nothing to carry over: 三 waits for 一 already, or 一 is done.
    d.deps.push(waits("t_000a", "t_000c"));
    assert_eq!(take_out(&d, &d.nodes[2]).steps.len(), 1);
    d.deps.pop();
    d.nodes[1].intent = "done".into();
    assert_eq!(take_out(&d, &d.nodes[2]).steps.len(), 1);
    assert!(!take_out_question(&d, &d.nodes[2]).contains("改为等"));
}

#[test]
fn a_merge_that_would_close_a_circle_is_refused_before_it_starts() {
    let mut d = three();
    // 一 → 三 → 二: 一 and 二 stand next to each other, with 三 to run between them.
    d.deps = vec![waits("t_000a", "t_000c"), waits("t_000c", "t_000b")];
    assert!(stuck(&d.nodes, &d.deps).is_empty());
    let why = merge(&d, &d.nodes[1], &d.nodes[2]).unwrap_err();
    assert!(why.contains("互相等"), "{why}");
    // 二.1 moves under 一, which waits for it.
    d.deps = vec![waits("t_00b1", "t_000a")];
    assert!(merge(&d, &d.nodes[1], &d.nodes[2]).is_err());
    d.deps.clear();
    assert!(merge(&d, &d.nodes[1], &d.nodes[2]).is_ok());
}

#[test]
fn unfinished_work_is_not_merged_into_a_finished_task() {
    let mut d = three();
    for intent in ["done", "verify"] {
        d.nodes[1].intent = intent.into();
        assert!(merge(&d, &d.nodes[1], &d.nodes[2]).is_err(), "{intent}");
    }
    d.nodes[1].intent = "done".into();
    d.nodes[2].intent = "done".into();
    assert!(merge(&d, &d.nodes[1], &d.nodes[2]).is_ok());
}

#[test]
fn stuck_sees_circles_through_the_tree() {
    let mut d = three();
    assert!(stuck(&d.nodes, &d.deps).is_empty());
    // 二 can't finish before 二.1, which would wait for it.
    d.deps.push(waits("t_000b", "t_00b1"));
    let s = stuck(&d.nodes, &d.deps);
    assert!(s.contains("t_00b1") && s.contains("t_000c") && !s.contains("t_000a"));
    // A task out of the plan holds nobody back.
    d.nodes[2].archived_at = Some("2026-12-23T00:00:00Z".into());
    assert!(stuck(&d.nodes, &d.deps).is_empty());
}
