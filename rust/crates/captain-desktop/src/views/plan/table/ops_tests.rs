use serde_json::json;

use super::super::super::actions::tests::{tree, valid};
use super::super::super::data::fixtures::node;
use super::super::super::data::{Dep, PlanData};
use super::*;

pub(in crate::views::plan::table) fn all_valid(e: &Edit) {
    for s in &e.steps {
        valid(s);
    }
}

/// Root with three siblings 1, 2, 3; 2 has a child and waits for 1, 3 waits for 2.
pub(in crate::views::plan::table) fn three() -> PlanData {
    let mut d = tree();
    d.nodes = vec![
        node("t_0001", None, "根"),
        node("t_000a", Some("t_0001"), "一"),
        node("t_000b", Some("t_0001"), "二"),
        node("t_00b1", Some("t_000b"), "二.1"),
        node("t_000c", Some("t_0001"), "三"),
    ];
    for n in &mut d.nodes {
        n.version = 5;
    }
    d.nodes[1].acceptance = "- a1\n- a2".into();
    d.nodes[2].acceptance = "- b1".into();
    d.nodes[2].brief = "b brief".into();
    d.deps = vec![
        Dep {
            blocker_id: "t_000a".into(),
            blocked_id: "t_000b".into(),
        },
        Dep {
            blocker_id: "t_000b".into(),
            blocked_id: "t_000c".into(),
        },
    ];
    d
}

#[test]
fn field_edits() {
    let d = three();
    let n = &d.nodes[1];
    assert!(rename(n, "  一 ").is_none());
    let a = rename(n, "新的").unwrap_or_else(|| unreachable!());
    valid(&a);
    let a = size(n, next_size(None));
    valid(&a);
    assert_eq!(a.call.params["patch"], json!({"size": "S"}));
    assert_eq!(next_size(Some("L")), None);
    all_valid(&Edit::from(size(n, None)));
    let a = edit_line(n, 1, "a2 改").unwrap_or_else(|| unreachable!());
    assert_eq!(a.call.params["patch"]["acceptance"], "- a1\n- a2 改");
    let a = edit_line(n, 0, " ").unwrap_or_else(|| unreachable!());
    assert_eq!(a.call.params["patch"]["acceptance"], "- a2");
    assert!(edit_line(n, 0, "a1").is_none());
    assert!(edit_line(n, 9, "x").is_none());
    let a = add_line(&d.nodes[4], "新条").unwrap_or_else(|| unreachable!());
    assert_eq!(a.call.params["patch"]["acceptance"], "a\n新条");
    valid(&a);
}

#[test]
fn adds_and_waits() {
    let d = three();
    let a = add_after(&d, &d.nodes[1], "插一个").unwrap_or_else(|| unreachable!());
    valid(&a);
    assert_eq!(a.call.params["before"], "t_000b");
    let a = add_top(&d, "最后").unwrap_or_else(|| unreachable!());
    valid(&a);
    assert_eq!(a.call.params["parentId"], "t_0001");
    assert!(add_top(&d, " ").is_none());
    let a = wait_for(&d, &d.nodes[4], &d.nodes[1]).unwrap_or_else(|e| unreachable!("{e}"));
    valid(&a);
    assert_eq!(
        a.call.params,
        json!({"blockerId": "t_000a", "blockedId": "t_000c"})
    );
    assert!(wait_for(&d, &d.nodes[2], &d.nodes[1]).is_err());
    assert!(wait_for(&d, &d.nodes[2], &d.nodes[2]).is_err());
    let a = stop_waiting("t_000b", "t_000a");
    valid(&a);
    assert_eq!(a.call.method, "task.removeDep");
}
