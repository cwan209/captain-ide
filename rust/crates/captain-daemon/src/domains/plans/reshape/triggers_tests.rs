use captain_core::{Core, Size};
use serde_json::json;

use super::signals::{budget_usd, facts, line};
use super::triggers::{Hint, hint, next_slot, open_root};
use crate::testkit::Harness;

#[test]
fn events_that_are_reasons() {
    let done = json!({"type": "task.updated", "entityId": "t_1",
        "payload": {"before": {"intent": "verify"}, "after": {"intent": "done"}}});
    assert_eq!(hint(&done), Some(Hint::Done("t_1".into())));
    let still = json!({"type": "task.updated", "entityId": "t_1",
        "payload": {"before": {"intent": "done"}, "after": {"intent": "done"}}});
    assert_eq!(hint(&still), None);
    let conflict = json!({"type": "task.logged", "entityId": "t_2",
        "payload": {"kind": "note", "text": "merge conflict: a.rs"}});
    assert_eq!(hint(&conflict), Some(Hint::Conflict("t_2".into())));
    let note = json!({"type": "task.logged", "entityId": "t_2", "payload": {"text": "hi"}});
    assert_eq!(hint(&note), None);
    let failed = json!({"type": "ask.created", "entityId": "a_1",
        "payload": {"ask": {"kind": "verify_fail", "taskId": "t_3"}}});
    assert_eq!(hint(&failed), Some(Hint::CheckFailed("t_3".into())));
    let question = json!({"type": "ask.created", "entityId": "a_1",
        "payload": {"ask": {"kind": "question", "taskId": "t_3"}}});
    assert_eq!(hint(&question), None);
    let run = json!({"type": "run.updated", "entityId": "r_1", "payload": {}});
    assert_eq!(hint(&run), Some(Hint::Run("r_1".into())));
}

#[test]
fn checks_are_spaced_and_capped_per_hour() {
    let gap = 600_000;
    assert_eq!(next_slot(&[], 1_000, gap, 3), 1_000);
    assert_eq!(next_slot(&[1_000], 2_000, gap, 3), 601_000);
    assert_eq!(next_slot(&[1_000], 900_000, gap, 3), 900_000);
    // Three in the last hour: the fourth waits until the oldest is an hour old.
    let recent = [0, 700_000, 1_400_000];
    assert_eq!(next_slot(&recent, 2_100_000, gap, 3), 3_600_000);
}

async fn create(h: &Harness, title: &str, parent: Option<&str>) -> String {
    let mut p =
        json!({"title": title, "brief": format!("do {title}"), "acceptance": "1. it works"});
    if let Some(parent) = parent {
        p["parentId"] = json!(parent);
    }
    h.ok("task.create", p).await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

async fn set_intent(h: &Harness, id: &str, intent: &str) {
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    h.ok(
        "task.update",
        json!({"id": id, "expectVersion": v, "patch": {"intent": intent}}),
    )
    .await;
}

/// A running tree: root approved, three subtasks.
async fn tree(h: &Harness) -> (String, Vec<String>) {
    let root = create(h, "root", None).await;
    let mut kids = Vec::new();
    for t in ["a", "b", "c"] {
        kids.push(create(h, t, Some(&root)).await);
    }
    let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
        .await;
    (root, kids)
}
#[tokio::test]
async fn only_running_trees_with_work_left_count() {
    let h = Harness::new(true).await;
    let draft = h
        .ok("task.create", json!({"title": "draft", "phase": "draft"}))
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let kid = create(&h, "kid", Some(&draft)).await;
    create(&h, "kid2", Some(&draft)).await;
    let nodes = h.store.query(Core::task_nodes).unwrap();
    assert_eq!(open_root(&nodes, &kid), None, "a draft is not running");

    let (root, kids) = tree(&h).await;
    let nodes = h.store.query(Core::task_nodes).unwrap();
    assert_eq!(open_root(&nodes, &kids[0]), Some(root.clone()));
    assert_eq!(open_root(&nodes, &root), None, "the top task itself");
    for k in &kids[1..] {
        set_intent(&h, k, "done").await;
    }
    let nodes = h.store.query(Core::task_nodes).unwrap();
    assert_eq!(
        open_root(&nodes, &kids[0]),
        None,
        "nothing else left to change"
    );
}

#[test]
fn budgets_grow_with_size_and_unsized_counts_as_m() {
    assert!(budget_usd(Some(Size::S)) < budget_usd(Some(Size::M)));
    assert!(budget_usd(Some(Size::M)) < budget_usd(Some(Size::L)));
    assert!((budget_usd(None) - budget_usd(Some(Size::M))).abs() < f64::EPSILON);
}

#[tokio::test]
async fn a_node_line_counts_its_conflicts() {
    let h = Harness::new(true).await;
    let (_, kids) = tree(&h).await;
    h.ok(
        "task.log",
        json!({"id": kids[0], "kind": "note", "text": "merge conflict: a.rs"}),
    )
    .await;
    let nodes = h.store.query(Core::task_nodes).unwrap();
    let n = nodes.get(&kids[0]).unwrap();
    let f = h.store.query(|c| facts(c, n, 0)).unwrap();
    assert_eq!(f.conflicts, 1);
    assert_eq!(f.worker_runs, 0);
    assert_eq!(
        line(n, &f),
        "state ready · worker cost $0.00 of a ~$4.00 budget (unsized) · worker time 0 min over 0 run(s) · failed checks 0 · merge conflicts 1"
    );
}
