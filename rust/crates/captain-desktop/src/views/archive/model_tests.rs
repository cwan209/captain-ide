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
}

#[test]
fn delete_needs_a_preview_then_a_confirm_on_the_same_entry() {
    let mut a = Archive::default();
    a.set(entries(&nodes()));
    assert_eq!(a.delete("old"), Act::Preview("old".into()));
    a.armed_with(
        "old",
        &json!({"tasks": 4, "runs": 1, "bytesFreed": 0, "dirtyWorktrees": [],
        "unmergedBranches": ["x"], "openPrs": [], "repo": "/w/captain-ide"}),
    );
    let s = a.armed.clone().unwrap().text;
    assert_eq!(
        s,
        "会删掉 4 个任务（仓库 captain-ide）、1 次运行和它们的日志；注意：1 个分支未合并"
    );
    // Another entry's delete starts over with its own preview.
    assert_eq!(a.delete("lone"), Act::Preview("lone".into()));
    assert!(a.armed.is_none());
    a.armed_with("old", &json!({}));
    assert_eq!(a.delete("old"), Act::Delete("old".into()));
    // Restore and Esc both take an armed delete back; Esc says whether it did.
    a.armed_with("old", &json!({}));
    assert_eq!(a.restore("old"), Act::Restore("old".into()));
    assert!(a.armed.is_none());
    a.armed_with("old", &json!({}));
    assert!(a.disarm());
    assert!(!a.disarm());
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
        "会删掉 1 个任务（无仓库，目录 x）、0 次运行和它们的日志；注意：1 个任务有没提交的改动，会一起删掉，2 个 PR 还开着"
    );
}

#[test]
fn an_armed_delete_names_the_files_that_go() {
    let mut a = Archive::default();
    a.set(entries(&nodes()));
    a.armed_with(
        "old",
        &json!({"tasks": 4, "runs": 1, "dirtyWorktrees": [
            {"taskId": "a1", "path": "/w/a1", "files": ["README.md"]}]}),
    );
    let left = a.armed.unwrap().left;
    assert_eq!(left.len(), 1);
    assert_eq!(left[0].title, "a1 任务");
    assert_eq!(left[0].files, ["README.md"]);
}
