use serde_json::json;

use super::super::super::actions::tests::valid;
use super::super::ops::tests::{all_valid, three};
use super::*;

#[test]
fn split_moves_the_tail_into_a_new_sibling_after_it() {
    let d = three();
    let e = split(&d, &d.nodes[1], 1).unwrap_or_else(|e| unreachable!("{e}"));
    all_valid(&e);
    assert_eq!(e.steps[0].call.method, "task.create");
    let p = &e.steps[0].call.params;
    assert_eq!(
        (p["title"].as_str(), p["before"].as_str()),
        (Some("一（二）"), Some("t_000b"))
    );
    assert_eq!(p["acceptance"], "- a2");
    assert_eq!(p["brief"], "从「一」拆出来：只做这里列的验收条。");
    assert_eq!(e.steps[1].call.params["patch"]["acceptance"], "- a1");
    assert!(e.ask.is_none());
    // 一 waits for nothing; 二 waits for 一, so 二 also waits for the new half.
    assert_eq!(e.wires.waits_for, Vec::<String>::new());
    assert_eq!(e.wires.waited_by, ["t_000b"]);
    let w = e.wires.calls("t_00ff");
    assert_eq!(w.len(), 1);
    valid(&w[0]);
    assert_eq!(
        w[0].call.params,
        json!({"blockerId": "t_00ff", "blockedId": "t_000b"})
    );
    assert!(split(&d, &d.nodes[1], 0).is_err());
    assert!(split(&d, &d.nodes[2], 1).is_err());
    assert!(split(&d, &d.nodes[0], 1).is_err());
    // The last sibling: the new task goes at the end.
    let mut d = d;
    d.nodes[4].acceptance = "- c1\n- c2".into();
    let e = split(&d, &d.nodes[4], 1).unwrap_or_else(|e| unreachable!("{e}"));
    assert!(e.steps[0].call.params.get("before").is_none());
}

#[test]
fn merge_moves_lines_children_and_waits_then_deletes() {
    let d = three();
    let e = merge(&d, &d.nodes[1], &d.nodes[2]).unwrap_or_else(|e| unreachable!("{e}"));
    all_valid(&e);
    let m: Vec<&str> = e.steps.iter().map(|s| s.call.method).collect();
    assert_eq!(
        m,
        ["task.update", "task.move", "task.addDep", "task.delete"]
    );
    assert_eq!(
        e.steps[0].call.params["patch"]["acceptance"],
        "- a1\n- a2\n- b1"
    );
    assert_eq!(e.steps[0].call.params["patch"]["brief"], "b\n\nb brief");
    assert_eq!(e.steps[1].call.params["newParentId"], "t_000a");
    // 二 waited for 一 (dropped: 一 is the one kept); 三 waited for 二 → now waits for 一.
    assert_eq!(
        e.steps[2].call.params,
        json!({"blockerId": "t_000a", "blockedId": "t_000c"})
    );
    assert!(e.steps[3].call.confirmed && e.ask.is_some());
    assert!(merge(&d, &d.nodes[1], &d.nodes[3]).is_err());
    assert!(merge(&d, &d.nodes[1], &d.nodes[1]).is_err());
}

#[test]
fn moves() {
    let d = three();
    let a = shift(&d, &d.nodes[2], true).unwrap_or_else(|e| unreachable!("{e}"));
    valid(&a);
    assert_eq!(a.call.params["before"], "t_000a");
    let a = shift(&d, &d.nodes[1], false).unwrap_or_else(|e| unreachable!("{e}"));
    assert_eq!(a.call.params["before"], "t_000c");
    let a = shift(&d, &d.nodes[2], false).unwrap_or_else(|e| unreachable!("{e}"));
    assert!(a.call.params.get("before").is_none());
    assert!(shift(&d, &d.nodes[1], true).is_err());
    assert!(shift(&d, &d.nodes[4], false).is_err());
    let a = indent(&d, &d.nodes[2]).unwrap_or_else(|e| unreachable!("{e}"));
    valid(&a);
    assert_eq!(a.call.params["newParentId"], "t_000a");
    assert!(indent(&d, &d.nodes[1]).is_err());
    let a = outdent(&d, &d.nodes[3]).unwrap_or_else(|e| unreachable!("{e}"));
    valid(&a);
    assert_eq!(
        (
            a.call.params["newParentId"].as_str(),
            a.call.params["before"].as_str()
        ),
        (Some("t_0001"), Some("t_000c"))
    );
    assert!(outdent(&d, &d.nodes[1]).is_err());
}

#[test]
fn dropping_a_row_puts_it_in_the_targets_place() {
    let d = three();
    let a = place_at(&d, &d.nodes[4], &d.nodes[1]).unwrap_or_else(|e| unreachable!("{e}"));
    valid(&a);
    assert_eq!(
        (
            a.call.params["newParentId"].as_str(),
            a.call.params["before"].as_str()
        ),
        (Some("t_0001"), Some("t_000a"))
    );
    // From above it goes below: onto the next row, and to the very end.
    let a = place_at(&d, &d.nodes[1], &d.nodes[2]).unwrap_or_else(|e| unreachable!("{e}"));
    assert_eq!(a.call.params["before"], "t_000c");
    let a = place_at(&d, &d.nodes[1], &d.nodes[4]).unwrap_or_else(|e| unreachable!("{e}"));
    assert!(a.call.params.get("before").is_none());
    // Into another parent's children.
    let a = place_at(&d, &d.nodes[1], &d.nodes[3]).unwrap_or_else(|e| unreachable!("{e}"));
    assert_eq!(a.call.params["newParentId"], "t_000b");
    assert!(place_at(&d, &d.nodes[2], &d.nodes[3]).is_err());
    assert!(place_at(&d, &d.nodes[0], &d.nodes[1]).is_err());
}

#[test]
fn the_merge_question_says_what_becomes_of_the_other_task() {
    let mut d = three();
    let ask = |d: &PlanData| {
        let e = merge(d, &d.nodes[1], &d.nodes[2]).unwrap_or_else(|e| unreachable!("{e}"));
        e.ask.unwrap_or_default()
    };
    assert_eq!(ask(&d), "把「二」并进「一」？「二」会被删除");
    let run = |task: &str| crate::views::plan::data::RunInfo {
        task_id: Some(task.into()),
        trial_id: Some("tr_1".into()),
        ..Default::default()
    };
    // The kept task's eval stays.
    d.runs.insert("r_1".into(), run("t_000a"));
    assert_eq!(ask(&d), "把「二」并进「一」？「二」会被删除");
    d.runs.insert("r_2".into(), run("t_000b"));
    assert_eq!(
        ask(&d),
        "把「二」并进「一」？「二」会被删除，它的评测结果也会一起删掉，不能恢复。"
    );
    d.nodes[2].phase = "approved".into();
    assert_eq!(
        ask(&d),
        "把「二」并进「一」？「二」会被归档，正在进行的运行会被停掉，以后能从归档页恢复。"
    );
}
