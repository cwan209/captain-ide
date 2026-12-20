use serde_json::json;

use super::*;

pub(crate) fn data() -> Data {
    let nodes = serde_json::from_value(json!([
        {"id": "t_1", "title": "网络重试", "parentId": null, "displayState": "running",
         "childCount": 2, "badges": {"done": 1, "total": 2, "costUsd": 0.25,
         "costIsEstimate": true, "running": 1, "failed": 0, "asksForUser": 0, "ownCostUsd": 0.0}},
        {"id": "t_2", "title": "退避", "parentId": "t_1", "displayState": "done",
         "verdict": {"stage": "agent", "result": "pass", "passed": 2, "total": 2},
         "model": "sonnet"},
        {"id": "t_3", "title": "测试", "parentId": "t_1", "displayState": "running"},
        {"id": "t_4", "title": "旧的", "parentId": "t_1", "displayState": "done",
         "archivedAt": "2026-12-19T00:00:00Z"},
        {"id": "t_5", "title": "另一棵", "displayState": "draft", "someNewField": 1},
    ]))
    .unwrap();
    let deps = serde_json::from_value(json!([
        {"blockerId": "t_2", "blockedId": "t_3"}, {"blockerId": "t_9", "blockedId": "t_3"},
    ]))
    .unwrap();
    Data {
        nodes,
        deps,
        ..Data::default()
    }
}

#[test]
fn items_are_depth_first_without_archived_nodes() {
    let d = data();
    let it = items(&d, None, &HashSet::new());
    let ids: Vec<_> = it.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["t_1", "t_2", "t_3", "t_5"]);
    assert_eq!(it[1].parent, Some(0));
    assert_eq!(it[2].depth, 1);
    assert_eq!(it[3].parent, None);
    assert_eq!(it[0].progress, Some((1, 2)));
    assert_eq!(it[0].meta, "~$0.25");
    assert_eq!(it[1].meta, "PASS 2/2 · sonnet");
    assert_eq!(it[1].status, Status::Done);
    assert_eq!(it[2].progress, None);
    // Only dependencies between shown items survive.
    assert_eq!(deps(&d, &it), [(1, 2)]);
}

#[test]
fn a_root_shows_its_subtree_and_folding_hides_children() {
    let d = data();
    let folded: HashSet<String> = ["t_1".to_owned()].into();
    let it = items(&d, Some("t_1"), &folded);
    assert_eq!(it.len(), 1);
    assert_eq!(it[0].folded, 2);
    assert!(items(&d, Some("t_404"), &HashSet::new()).is_empty());
}

#[test]
fn a_parent_loop_in_bad_data_still_ends() {
    let d = Data {
        nodes: serde_json::from_value(json!([
            {"id": "a", "parentId": null}, {"id": "b", "parentId": "c"}, {"id": "c", "parentId": "b"},
        ]))
        .unwrap(),
        ..Data::default()
    };
    assert_eq!(items(&d, None, &HashSet::new()).len(), 1);
    // A root asked for by id still draws its loop once.
    assert_eq!(items(&d, Some("b"), &HashSet::new()).len(), 2);
}
