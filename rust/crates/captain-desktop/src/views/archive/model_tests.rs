use serde_json::json;

use super::*;

fn n(id: &str, parent: Option<&str>, archived: bool) -> Node {
    Node {
        id: id.into(),
        title: format!("{id} 任务"),
        parent_id: parent.map(Into::into),
        archived_at: archived.then(|| "2026-12-19T00:00:00Z".into()),
        ..Node::default()
    }
}

fn nodes() -> Vec<Node> {
    vec![
        n("keep", None, false),
        n("old", None, true),
        n("a", Some("old"), true),
        n("b", Some("old"), true),
        n("a1", Some("a"), true),
        // Archived on its own under a live parent: an entry of its own.
        n("lone", Some("keep"), true),
    ]
}

#[test]
fn archived_roots_carry_their_subtree_depth_first() {
    let e = entries(&nodes());
    let roots: Vec<_> = e.iter().map(|e| e.root.id.as_str()).collect();
    assert_eq!(roots, ["old", "lone"]);
    let kids: Vec<_> = e[0].kids.iter().map(|(d, k)| (*d, k.id.as_str())).collect();
    assert_eq!(kids, [(1, "a"), (2, "a1"), (1, "b")]);
    assert!(e[1].kids.is_empty());
    assert_eq!(e[0].part_of, None);
    assert!(e[1].meta(0).ends_with("1 个任务 · 属于「keep 任务」"));
}

#[test]
fn one_put_into_another_says_which_has_its_work_now() {
    let mut nodes = nodes();
    nodes[0].reshaped = vec![crate::store::model::Reshaped {
        how: "merged".into(),
        task_id: "lone".into(),
        ..Default::default()
    }];
    let e = entries(&nodes);
    assert!(e[1].meta(0).ends_with(" · 并入了「keep 任务」"));
    assert_eq!(e[0].merged_into, None);
}

#[test]
fn the_one_archived_last_comes_first() {
    let mut nodes = nodes();
    nodes[5].archived_at = Some("2026-12-23T08:04:00Z".into());
    let e = entries(&nodes);
    let roots: Vec<_> = e.iter().map(|e| e.root.id.as_str()).collect();
    assert_eq!(roots, ["lone", "old"]);
}

#[test]
fn delete_needs_a_preview_then_a_confirm_on_the_same_entry() {
    let mut a = Archive::default();
    a.set(entries(&nodes()));
    assert_eq!(a.ask("old"), Some(Act::Preview("old".into())));
    a.armed_with(
        "old",
        &json!({"tasks": 4, "runs": 1, "bytesFreed": 0, "dirtyWorktrees": [],
        "unmergedBranches": ["x"], "openPrs": [], "repo": "/w/captain-ide"}),
    );
    let s = a.armed.clone().unwrap().1;
    assert_eq!(
        s,
        "会删掉 4 个任务（仓库 captain-ide）、1 次运行和它们的日志；注意：1 个分支未合并"
    );
    // Another entry's delete starts over with its own preview.
    assert_eq!(a.ask("lone"), Some(Act::Preview("lone".into())));
    assert!(a.armed.is_none());
    a.armed_with("old", &json!({}));
    assert_eq!(a.confirm(), Some(Act::Delete("old".into())));
    assert_eq!(a.confirm(), None);
    // Restore and the delete button itself both take the question back.
    a.armed_with("old", &json!({}));
    assert_eq!(a.restore("old"), Act::Restore("old".into()));
    assert!(a.armed.is_none());
    a.armed_with("old", &json!({}));
    assert_eq!(a.ask("old"), None);
    assert!(a.armed.is_none());
}

#[test]
fn new_data_drops_a_selection_or_armed_delete_that_went_away() {
    let mut a = Archive::default();
    a.set(entries(&nodes()));
    a.selected = Some("old".into());
    a.armed_with("old", &json!({}));
    assert_eq!(a.title("old"), "old 任务");
    a.set(entries(&[n("lone", None, true)]));
    assert_eq!((a.selected.clone(), a.armed.clone()), (None, None));
    assert_eq!(a.title("old"), "");
}

#[test]
fn a_no_repo_tree_says_which_directory_goes() {
    let s = summary(
        &json!({"tasks": 1, "runs": 0, "dir": "/tmp/x", "repo": null,
        "dirtyWorktrees": ["w"], "openPrs": ["#1", "#2"]}),
    );
    assert_eq!(
        s,
        "会删掉 1 个任务（无仓库，目录 x）、0 次运行和它们的日志；注意：1 个任务有没提交的改动，2 个 PR 还开着"
    );
}

#[test]
fn it_says_that_kept_lessons_stay() {
    let s = summary(&json!({"tasks": 1, "runs": 2, "lessons": 2}));
    assert!(
        s.ends_with("从它记下的 2 条经验还在，不想要就去资料里丢掉"),
        "{s}"
    );
    assert!(!summary(&json!({"tasks": 1, "lessons": 0})).contains("经验"));
}
