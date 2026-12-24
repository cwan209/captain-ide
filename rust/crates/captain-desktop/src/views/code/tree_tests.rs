use std::collections::HashSet;
use std::time::{Duration, Instant};

use captain_protocol::{CaptainError, ErrorCode};
use serde_json::{Value, json};

use super::state::CodeState;
use super::tree::{FileTree, language};

const T1: &str = "t_00000000000000000000000000000001";
const T2: &str = "t_00000000000000000000000000000002";

fn diff() -> Value {
    json!({
        "taskId": T1, "view": "tree", "base": "abc", "head": "def", "patch": null,
        "truncated": false, "note": null,
        "files": [
            {"path": "src/a.rs", "oldPath": null, "status": "modified", "additions": 3,
             "deletions": 1, "binary": false, "tasks": [T1]},
            {"path": "src/new.rs", "oldPath": "src/old.rs", "status": "renamed", "additions": 0,
             "deletions": 0, "binary": false, "tasks": [T1]},
            {"path": "logo.png", "oldPath": null, "status": "added", "additions": null,
             "deletions": null, "binary": true, "tasks": [T1]},
        ],
        "pending": [{"taskId": T2, "title": "写测试", "view": "worktree", "files": [
            {"path": "tests/a.rs", "oldPath": null, "status": "added", "additions": 9,
             "deletions": 0, "binary": false, "tasks": [T2]}]}],
        "overlaps": [{"path": "src/a.rs", "taskIds": [T1, T2]}],
    })
}

#[test]
fn asks_again_only_when_stale() {
    let mut s = CodeState::default();
    let t0 = Instant::now();
    assert!(s.wants_diff(T1, t0));
    s.asked(T1, t0);
    assert!(!s.wants_diff(T1, t0 + Duration::from_secs(1)));
    assert!(s.wants_diff(T1, t0 + Duration::from_secs(3)));
}

#[test]
fn a_tree_without_a_repository_asks_for_its_files() {
    let mut s = CodeState::default();
    let mut none = diff();
    none["view"] = json!("none");
    none["files"] = json!([]);
    let next = s.on_diff(T1, Ok(none));
    assert_eq!(next.map(|c| c.method), Some("code.tree"));
    assert!(s.is_plain(T1));
    s.on_tree(
        T1,
        Ok(
            json!({"root": {"kind": "worktree", "rev": null, "taskId": T1},
        "files": ["notes/todo.md"], "truncated": false}),
        ),
    );
    assert_eq!(
        s.plain_files(T1).map(|t| t.files.clone()),
        Some(vec!["notes/todo.md".into()])
    );
}

#[test]
fn a_failed_diff_keeps_why_and_a_later_success_clears_it() {
    let mut s = CodeState::default();
    let err = CaptainError::new(ErrorCode::NotFound, "没有这个任务");
    assert_eq!(s.on_diff(T1, Err(err)), None);
    assert_eq!(s.error(T1), Some("没有这个任务"));
    s.on_diff(T1, Ok(diff()));
    assert_eq!(s.error(T1), None);
    assert_eq!(s.rows(T1).len(), 4);
}

#[test]
fn languages_by_extension_and_name() {
    assert_eq!(language("src/main.rs"), Some("rust"));
    assert_eq!(language("ui/App.TSX"), Some("tsx"));
    assert_eq!(language("Dockerfile"), Some("dockerfile"));
    assert_eq!(language("LICENSE"), None);
}

#[test]
fn browser_shows_folders_first_and_only_open_children() {
    let t = FileTree::from_paths(&[
        "src/b.rs",
        "README.md",
        "src/a/x.rs",
        "Cargo.toml",
        "src/A.rs",
    ]);
    let names = |open: &HashSet<String>| {
        t.rows(open)
            .into_iter()
            .map(|r| format!("{}{}", "  ".repeat(r.depth), r.name))
            .collect::<Vec<_>>()
    };
    assert_eq!(names(&HashSet::new()), ["src", "Cargo.toml", "README.md"]);
    let open: HashSet<String> = FileTree::parents("src/a/x.rs").into_iter().collect();
    assert_eq!(
        names(&open),
        [
            "src",
            "  a",
            "    x.rs",
            "  A.rs",
            "  b.rs",
            "Cargo.toml",
            "README.md"
        ]
    );
    assert_eq!(t.rows(&open)[2].path, "src/a/x.rs");
}

#[test]
fn folders_with_nothing_but_a_folder_share_a_row() {
    let t = FileTree::from_paths(&["app/src/main/A.java", "app/src/main/x/B.java", "web/a/b.ts"]);
    let open: HashSet<String> = FileTree::parents("app/src/main/A.java")
        .into_iter()
        .collect();
    let rows: Vec<(String, String)> = t
        .rows(&open)
        .into_iter()
        .map(|r| (r.name, r.path))
        .collect();
    let row = |name: &str, path: &str| (name.to_owned(), path.to_owned());
    assert_eq!(
        rows,
        [
            row("app/src/main", "app/src/main"),
            row("x", "app/src/main/x"),
            row("A.java", "app/src/main/A.java"),
            row("web/a", "web/a"),
        ]
    );
}
