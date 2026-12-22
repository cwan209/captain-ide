use std::path::Path;

use serde_json::json;

use crate::domains::git::send_back::logged;
use crate::domains::git::worktrees::tests::{Fx, fx};
use crate::testkit::{commit_file, create, set_intent, sh_git};
use captain_core::TaskIntent;

/// A finished subtask that put `file` under version control although the repository ignores it.
async fn child_adds(f: &Fx, file: &str) -> (String, String) {
    commit_file(f.wt.workspace(), ".gitignore", "out*\n");
    let root = create(&f.store, json!({"title": "root"})).id;
    let parent = f.wt.ensure(&root).await.unwrap().path;
    let child = create(&f.store, json!({"title": "a", "parentId": root}));
    let dir = f.wt.ensure(&child.id).await.unwrap().path;
    let path = Path::new(&dir).join(file);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, "theirs\n").unwrap();
    sh_git(Path::new(&dir), &["add", "-f", file]);
    sh_git(Path::new(&dir), &["commit", "-qm", "add it"]);
    set_intent(&f.store, &child.id, TaskIntent::Done);
    (root, parent)
}

fn note(f: &Fx, root: &str) -> Option<String> {
    let mut notes = logged(&f.store, root).unwrap().into_iter();
    notes.find(|n| n.contains("were not in git"))
}

fn kept(note: &str) -> &Path {
    Path::new(note.rsplit_once(" are in ").unwrap().1.trim())
}

/// Exploratory G1 (12/22): the parent's own `out.csv` was gone for good.
#[tokio::test]
async fn an_ignored_file_a_subtask_replaces_is_kept_and_named() {
    let f = fx();
    let (root, parent) = child_adds(&f, "out.csv").await;
    let file = Path::new(&parent).join("out.csv");
    std::fs::write(&file, "mine\n").unwrap();
    assert!(f.wt.integrate(&root).await.unwrap().is_empty());
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "theirs\n");
    let note = note(&f, &root).unwrap();
    assert!(note.contains("not in git: out.csv."), "{note}");
    let old = std::fs::read_to_string(kept(&note).join("out.csv"));
    assert_eq!(old.unwrap(), "mine\n");
}

#[tokio::test]
async fn an_ignored_file_where_a_directory_goes_is_kept_too() {
    let f = fx();
    let (root, parent) = child_adds(&f, "out/deep/a.csv").await;
    std::fs::write(Path::new(&parent).join("out"), "mine\n").unwrap();
    assert!(f.wt.integrate(&root).await.unwrap().is_empty());
    let note = note(&f, &root).unwrap();
    let old = std::fs::read_to_string(kept(&note).join("out"));
    assert_eq!(old.unwrap(), "mine\n");
}

#[tokio::test]
async fn nothing_is_kept_when_nothing_is_lost() {
    let f = fx();
    let (root, parent) = child_adds(&f, "out.csv").await;
    let parent = Path::new(&parent);
    // Nothing in the way of what the subtask adds, and one that is the same already.
    std::fs::write(parent.join("out.log"), "mine\n").unwrap();
    std::fs::write(parent.join("out.csv"), "theirs\n").unwrap();
    assert!(f.wt.integrate(&root).await.unwrap().is_empty());
    assert_eq!(note(&f, &root), None);
    assert!(parent.join("out.log").exists());
    assert!(!f.tmp.path().join("home/kept-files").exists());
}

#[tokio::test]
async fn a_merge_that_fails_leaves_the_file_and_no_copy() {
    let f = fx();
    let (root, parent) = child_adds(&f, "out.csv").await;
    let parent = Path::new(&parent);
    std::fs::write(parent.join("out.csv"), "mine\n").unwrap();
    // Not ignored, so git refuses the merge.
    let all = f.store.query(captain_core::Core::worktrees_all).unwrap();
    let child = all.iter().find(|w| w.task_id != root).unwrap();
    commit_file(Path::new(&child.path), "plain.txt", "theirs\n");
    std::fs::write(parent.join("plain.txt"), "mine\n").unwrap();
    assert_eq!(f.wt.integrate(&root).await.unwrap().len(), 1);
    for file in ["out.csv", "plain.txt"] {
        let now = std::fs::read_to_string(parent.join(file)).unwrap();
        assert_eq!(now, "mine\n");
    }
    assert_eq!(note(&f, &root), None);
    let copies = f.tmp.path().join("home/kept-files").join(&root);
    assert_eq!(std::fs::read_dir(copies).unwrap().count(), 0);
}
