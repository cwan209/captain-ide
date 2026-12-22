use super::super::super::data::Dep;
use super::super::super::data::fixtures::node;
use super::super::ops::tests::three;
use super::*;

fn one_two() -> Merge {
    Merge {
        keep: "t_000a".into(),
        gone: "t_000b".into(),
    }
}

/// `three()` after every step of the merge but the delete.
fn carried() -> PlanData {
    let mut d = three();
    d.nodes[1].acceptance = "- a1\n- a2\n- b1".into();
    d.nodes[3].parent_id = Some("t_000a".into());
    d.deps.push(Dep {
        blocker_id: "t_000a".into(),
        blocked_id: "t_000c".into(),
    });
    d
}

#[test]
fn deletes_only_what_was_carried_over() {
    let (then, m) = (three(), one_two());
    assert_eq!(m.may_delete(&then, &carried()), Ok(()));
    let refused = |change: &dyn Fn(&mut PlanData)| {
        let mut now = carried();
        change(&mut now);
        assert!(m.may_delete(&then, &now).is_err());
    };
    refused(&|d| d.nodes[2].acceptance.push_str("\n- new"));
    refused(&|d| d.nodes[2].brief.push_str(" new"));
    refused(&|d| d.nodes[2].title = "new".into());
    refused(&|d| d.nodes[2].phase = "approved".into());
    refused(&|d| d.nodes.push(node("t_00b2", Some("t_000b"), "new")));
    refused(&|d| {
        d.nodes.push(node("t_000d", Some("t_0001"), "new"));
        d.deps.push(Dep {
            blocker_id: "t_000d".into(),
            blocked_id: "t_000b".into(),
        });
    });
    // The task everything went to is gone: what is left is the only copy.
    refused(&|d| d.nodes[1].archived_at = Some("2026-12-22T00:00:00Z".into()));
    refused(&|d| {
        d.nodes.remove(2);
    });
}

#[test]
fn merging_again_adds_nothing_twice() {
    let e = one_two()
        .plan(&carried())
        .unwrap_or_else(|e| unreachable!("{e}"));
    let m: Vec<&str> = e.steps.iter().map(|s| s.call.method).collect();
    assert_eq!(m, ["task.update", "task.delete"]);
    assert_eq!(
        e.steps[0].call.params["patch"]["acceptance"],
        "- a1\n- a2\n- b1"
    );
}

#[test]
fn a_task_that_is_gone_can_not_be_merged() {
    let mut d = three();
    d.nodes.remove(2);
    assert!(one_two().plan(&d).is_err());
}
