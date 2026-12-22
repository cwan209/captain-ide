use serde_json::json;

use super::super::actions::tests::{tree, valid};
use super::*;

#[test]
fn tree_edits() {
    let mut d = tree();
    let c = set(&d.nodes[2], Setting::Model, Some("sonnet"));
    valid(&c);
    assert_eq!(c.call.params["patch"], json!({"model": "sonnet"}));
    let c = set(&d.nodes[2], Setting::Effort, None);
    valid(&c);
    assert_eq!(c.ok, "effort → 默认");
    valid(&split(&d.nodes[2], "写测试").unwrap_or_else(|| unreachable!()));
    let c = delete(&d.nodes[2]);
    assert!(c.confirm);
    assert_eq!(c.call.method, "task.delete");
    valid(&c);
    d.nodes[2].phase = "approved".into();
    let c = delete(&d.nodes[2]);
    assert_eq!((c.call.method, c.confirm), ("task.archive", true));
    valid(&c);
}

#[test]
fn reparent_refuses_cycles_and_no_ops() {
    let d = tree();
    let (root, back, api, front) = (&d.nodes[0], &d.nodes[1], &d.nodes[2], &d.nodes[3]);
    let c = reparent(&d, api, front).unwrap_or_else(|e| unreachable!("{e}"));
    valid(&c);
    assert_eq!(c.call.params["newParentId"], "t_0004");
    assert!(reparent(&d, back, api).is_err());
    assert!(reparent(&d, back, back).is_err());
    assert!(reparent(&d, api, back).is_err());
    assert!(reparent(&d, root, front).is_err());
}

#[test]
fn deleting_says_what_goes_with_it_and_if_it_comes_back() {
    let mut d = tree();
    let q = |d: &PlanData, i: usize| delete_question(d, &d.nodes[i]);
    assert_eq!(
        q(&d, 1),
        "确定要删除「后端」和它下面的 1 个子任务吗？不能恢复。"
    );
    assert_eq!(q(&d, 2), "确定要删除「接口」吗？不能恢复。");
    d.nodes[1].phase = "approved".into();
    assert!(q(&d, 1).starts_with("确定要归档「后端」和它下面的 1 个子任务吗？"));
}

#[test]
fn a_bare_title_under_an_approved_plan_stays_a_draft() {
    let mut d = tree();
    let add = |d: &PlanData| split(&d.nodes[1], "写测试").unwrap_or_else(|| unreachable!());
    // In a draft plan it joins the draft; nothing to say.
    assert!(add(&d).call.params.get("phase").is_none());
    assert!(!starts_alone(&d, &d.nodes[2]));
    d.nodes[1].phase = "approved".into();
    let a = add(&d);
    valid(&a);
    assert_eq!(a.call.params["phase"], "draft");
    assert!(a.ok.contains("批准并开始"));
    // 接口 is still a draft under it: it can be approved from its row.
    assert!(starts_alone(&d, &d.nodes[2]));
}

#[test]
fn deleting_a_draft_says_its_evals_go_too() {
    let mut d = tree();
    assert!(!delete_question(&d, &d.nodes[1]).contains("评测"));
    // On the task under it.
    let run = crate::views::plan::data::RunInfo {
        task_id: Some(d.nodes[2].id.clone()),
        trial_id: Some("tr_1".into()),
        ..Default::default()
    };
    d.runs.insert("r_1".into(), run);
    assert!(delete_question(&d, &d.nodes[1]).ends_with("吗？评测结果也会一起删掉，不能恢复。"));
    assert!(delete_question(&d, &d.nodes[2]).contains("评测结果"));
    assert!(!delete_question(&d, &d.nodes[3]).contains("评测"));
}
