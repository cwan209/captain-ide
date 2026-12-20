use serde_json::json;

use super::*;

fn data() -> TreeData {
    TreeData::from_result(&json!({
        "nodes": [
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
        ],
        "deps": [{"blockerId": "t_2", "blockedId": "t_3"}, {"blockerId": "t_9", "blockedId": "t_3"}],
    }))
    .unwrap()
}

#[test]
fn items_are_depth_first_without_archived_nodes() {
    let d = data();
    let it = items(&d, None, &HashSet::new(), &Live::default());
    let ids: Vec<_> = it.iter().map(|i| i.id.as_str()).collect();
    assert_eq!(ids, ["t_1", "t_2", "t_3", "t_5"]);
    assert_eq!(it[1].parent, Some(0));
    assert_eq!(it[2].depth, 1);
    assert_eq!(it[3].parent, None);
    assert_eq!(it[0].progress, Some((1, 2)));
    assert_eq!(it[0].meta, "~$0.25");
    assert_eq!(it[1].meta, "PASS 2/2 · sonnet");
    assert_eq!(it[2].progress, None);
    // Only dependencies between shown items survive.
    assert_eq!(deps(&d, &it), [(1, 2)]);
}

#[test]
fn a_root_shows_its_subtree_and_folding_hides_children() {
    let d = data();
    let folded: HashSet<String> = ["t_1".to_owned()].into();
    let it = items(&d, Some("t_1"), &folded, &Live::default());
    assert_eq!(it.len(), 1);
    assert_eq!(it[0].folded, 2);
    assert!(items(&d, Some("t_404"), &HashSet::new(), &Live::default()).is_empty());
}

#[test]
fn asks_win_then_idle_leaves_then_the_daemon_state() {
    let d = data();
    let mut live = Live::default();
    let state = |live: &Live, id: &str| {
        let n = d.nodes.iter().find(|n| n.id == id).unwrap();
        Status::of(n, live)
    };
    assert_eq!(state(&live, "t_3"), Status::Running);
    live.idle.insert("t_3".into());
    live.idle.insert("t_1".into());
    assert_eq!(state(&live, "t_3"), Status::Idle);
    // The parent's leader idles while children work: still running.
    assert_eq!(state(&live, "t_1"), Status::Running);
    live.verifying.insert("t_3".into());
    assert_eq!(state(&live, "t_3"), Status::Verifying);
    live.asks.insert("t_3".into());
    assert_eq!(state(&live, "t_3"), Status::NeedsYou);
    assert_eq!(state(&live, "t_5"), Status::Draft);
}

#[test]
fn only_needs_you_is_red_and_only_done_is_green() {
    use Status::*;
    let all = [
        NeedsYou, Running, Idle, Verifying, Failed, Blocked, Draft, Todo, Done, Cancelled, Option,
        Archived,
    ];
    for s in all {
        let want = match s {
            NeedsYou => Tone::NeedsYou,
            Done => Tone::Success,
            _ => Tone::Neutral,
        };
        assert_eq!(s.tone(), want, "{s:?}");
    }
    // Every state has its own shape, so none relies on colour alone.
    let shapes: HashSet<_> = all.iter().map(|s| s.shape()).collect();
    assert_eq!(shapes.len(), all.len());
}

#[test]
fn a_parent_loop_in_bad_data_still_ends() {
    let d = TreeData::from_result(&json!({"nodes": [
        {"id": "a", "parentId": null}, {"id": "b", "parentId": "c"}, {"id": "c", "parentId": "b"},
    ]}))
    .unwrap();
    let it = items(&d, None, &HashSet::new(), &Live::default());
    assert_eq!(it.len(), 1);
    assert!(TreeData::from_result(&json!({"nodes": 3})).is_err());
}

#[test]
fn usd_matches_the_tui() {
    assert_eq!(usd(123.4, false), "$123");
    assert_eq!(usd(0.25, false), "$0.25");
    assert_eq!(usd(0.0421, true), "~$0.042");
}
