use std::path::{Path, PathBuf};

use serde_json::json;

use super::super::TaskPlace;
use super::super::tests::{Fx, fx};
use super::Undo;
use crate::testkit::{create, sh_git};

struct Checked {
    f: Fx,
    id: String,
    place: TaskPlace,
    dir: PathBuf,
}

impl Checked {
    async fn new() -> Self {
        let f = fx();
        let t = create(&f.store, json!({"title": "t"}));
        let dir = PathBuf::from(f.wt.ensure(&t.id).await.unwrap().path);
        let place = f.wt.place(&t.id).await.unwrap();
        std::fs::write(dir.join("wip.txt"), "worker's\n").unwrap();
        Self {
            f,
            id: t.id,
            place,
            dir,
        }
    }

    async fn state(&self) -> String {
        self.f.wt.state_of(&self.place).await.unwrap()
    }

    async fn undo(&self, before: &str) -> Undo {
        self.f.wt.undo(&self.place, &self.id, before).await.unwrap()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.dir.join(name), text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.dir.join(name)).unwrap()
    }

    fn saved_branches(&self) -> String {
        sh_git(&self.dir, &["branch", "--list", "captain/*-saved-*"])
    }
}

/// Exploratory G2 (12/22): the edits may be the person's.
#[tokio::test]
async fn what_is_undone_is_kept_on_a_branch() {
    let c = Checked::new().await;
    let before = c.state().await;
    c.write("README.md", "my edit\n");
    c.write("notes.md", "my notes\n");
    let u = c.undo(&before).await;
    assert!(u.done);
    assert_eq!(c.read("README.md"), "hello\n");
    assert!(c.dir.join("wip.txt").exists() && !c.dir.join("notes.md").exists());
    let kept = u.kept.unwrap();
    assert_eq!(kept.files, ["README.md", "notes.md"]);
    let show = |f: &str| sh_git(&c.dir, &["show", &format!("{}:{f}", kept.branch)]);
    assert_eq!(show("README.md"), "my edit");
    assert_eq!(show("notes.md"), "my notes");
}

#[tokio::test]
async fn a_file_dirty_before_is_left_alone() {
    let c = Checked::new().await;
    let before = c.state().await;
    // #177: noticed by its content, since `git status` reads the same.
    c.write("wip.txt", "worker's\nmore\n");
    c.write("README.md", "my edit\n");
    assert_ne!(c.state().await, before);
    assert_eq!(c.undo(&before).await, Undo::default());
    assert_eq!(c.read("wip.txt"), "worker's\nmore\n");
    assert_eq!(c.read("README.md"), "my edit\n");
    assert_eq!(c.saved_branches(), "");
}

/// A commit cannot hold a repository made inside the worktree; deleting it would lose it.
#[tokio::test]
async fn what_cannot_be_kept_is_not_undone() {
    let c = Checked::new().await;
    let before = c.state().await;
    let inner = c.dir.join("inner");
    std::fs::create_dir(&inner).unwrap();
    sh_git(&inner, &["init", "-q"]);
    std::fs::write(inner.join("a.txt"), "a").unwrap();
    assert_eq!(c.undo(&before).await, Undo::default());
    assert!(Path::new(&inner).join("a.txt").exists());
}

#[tokio::test]
async fn caches_of_a_test_run_go_without_a_branch() {
    let c = Checked::new().await;
    let before = c.state().await;
    std::fs::create_dir(c.dir.join("__pycache__")).unwrap();
    c.write("__pycache__/x.pyc", "junk");
    let u = c.undo(&before).await;
    assert!(u.done && u.kept.is_none());
    assert_eq!(c.saved_branches(), "");
}
