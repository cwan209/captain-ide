use super::super::super::actions::tests::tree;
use super::super::super::data::Dep;
use super::*;

#[test]
fn a_brief_says_what_the_task_does_in_its_first_paragraph() {
    assert_eq!(
        says("## Why\n\nReaders hold a **book**\nonline.\n\nUse the stock service."),
        "Readers hold a book online."
    );
    assert_eq!(
        says("读者在网上留书，\n到店里取。"),
        "读者在网上留书，到店里取。"
    );
    assert_eq!(says("```rust\nfn a() {}\n```\n- 加一张表"), "加一张表");
    assert_eq!(says("加一张表\n```sql\ncreate\n```\n后面"), "加一张表");
    assert_eq!(says("  \n"), "");
}

#[test]
fn a_task_in_a_waiting_group_does_not_start_at_once() {
    let mut d = tree();
    assert!(starts_at_once(&d, "t_0003"));
    // t_0003 is in t_0002, which now waits for t_0004.
    d.deps = vec![Dep {
        blocker_id: "t_0004".into(),
        blocked_id: "t_0002".into(),
    }];
    assert!(!starts_at_once(&d, "t_0003"));
    assert!(starts_at_once(&d, "t_0004"));
}

#[test]
fn only_tasks_that_are_worked_on_count() {
    let mut d = tree();
    for (i, w) in [(1, 0), (2, 1), (3, 0)] {
        d.nodes[i].wave = Some(w);
    }
    // t_0002 is a group.
    assert_eq!(tasks_and_steps(&d), (2, 2));
}
