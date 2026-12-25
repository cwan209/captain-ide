use std::path::PathBuf;

use serde_json::json;

use super::super::tests::{Fx, fx};
use super::*;
use crate::testkit::{commit_file, create, live_run, set_intent};

/// A task whose worktree has what a build leaves, and other ignored files.
async fn built(f: &Fx, title: &str) -> (String, PathBuf) {
    let id = create(&f.store, json!({"title": title})).id;
    let dir = PathBuf::from(f.wt.ensure(&id).await.unwrap().path);
    commit_file(&dir, ".gitignore", "target/\ndata/\n.env\n");
    let put = |file: &str, text: &[u8]| {
        let at = dir.join(file);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, text).unwrap();
    };
    put("rust/target/CACHEDIR.TAG", SIGNATURE);
    put("rust/target/debug/app", b"x");
    put("data/set.csv", b"x");
    put(".env", b"KEY=1");
    put("notes.md", b"not committed");
    (id, dir)
}

#[tokio::test]
async fn only_marked_caches_of_finished_tasks_go() {
    let f = fx();
    let (done, done_dir) = built(&f, "done").await;
    let (_, open_dir) = built(&f, "open").await;
    let (talking, talking_dir) = built(&f, "talking").await;
    set_intent(&f.store, &done, TaskIntent::Done);
    set_intent(&f.store, &talking, TaskIntent::Done);
    live_run(&f.store, Some(&talking), captain_core::RunRole::Worker);

    assert_eq!(f.wt.drop_build_output(&Tidy::Finished).await.unwrap(), 1);
    assert!(!done_dir.join("rust/target").exists());
    for kept in ["data/set.csv", ".env", "notes.md"] {
        assert!(done_dir.join(kept).exists(), "{kept}");
    }
    for dir in [open_dir, talking_dir] {
        assert!(dir.join("rust/target/debug/app").exists());
    }
    assert_eq!(f.wt.drop_build_output(&Tidy::Finished).await.unwrap(), 0);
}

#[tokio::test]
async fn a_directory_in_git_stays_whatever_it_says() {
    let f = fx();
    let (id, dir) = built(&f, "t").await;
    std::fs::create_dir_all(dir.join("fixtures")).unwrap();
    let tag = std::str::from_utf8(SIGNATURE).unwrap();
    commit_file(&dir, "fixtures/CACHEDIR.TAG", tag);
    set_intent(&f.store, &id, TaskIntent::Done);
    assert_eq!(f.wt.drop_build_output(&Tidy::Finished).await.unwrap(), 1);
    assert!(dir.join("fixtures/CACHEDIR.TAG").exists());
}

#[tokio::test]
async fn a_worktree_with_the_persons_terminal_in_it_stays() {
    let f = fx();
    let (id, dir) = built(&f, "t").await;
    set_intent(&f.store, &id, TaskIntent::Done);
    let mut shell = std::process::Command::new("sleep")
        .arg("60")
        .current_dir(dir.join("rust"))
        .spawn()
        .unwrap();
    assert_eq!(f.wt.drop_build_output(&Tidy::Finished).await.unwrap(), 0);
    assert!(dir.join("rust/target/debug/app").exists());
    shell.kill().unwrap();
    shell.wait().unwrap();
    assert_eq!(f.wt.drop_build_output(&Tidy::Finished).await.unwrap(), 1);
}

/// A merged subtask with what a website build leaves, and what may be the only copy.
async fn merged_site(f: &Fx, root: &str, title: &str) -> (String, PathBuf) {
    let id = create(&f.store, json!({"title": title, "parentId": root})).id;
    let dir = PathBuf::from(f.wt.ensure(&id).await.unwrap().path);
    let ignored = ".next/\nnode_modules/\ndist/\n.env\n*.db\n";
    commit_file(&dir, ".gitignore", ignored);
    for file in [
        "web/.next/BUILD_ID",
        "web/node_modules/p/index.js",
        "dist/a.js",
        ".env",
        "dev.db",
    ] {
        let at = dir.join(file);
        std::fs::create_dir_all(at.parent().unwrap()).unwrap();
        std::fs::write(at, "x").unwrap();
    }
    set_intent(&f.store, &id, TaskIntent::Done);
    f.wt.integrate(root).await.unwrap();
    (id, dir)
}

fn later() -> Tidy {
    Tidy::MergedBefore("9999".into())
}

#[tokio::test]
async fn a_merged_subtask_gives_up_only_what_a_build_makes_anew() {
    let f = fx();
    let root = create(&f.store, json!({"title": "root"})).id;
    f.wt.ensure(&root).await.unwrap();
    let (_, dir) = merged_site(&f, &root, "a").await;
    let (alone, alone_dir) = built(&f, "a finished task of its own").await;
    set_intent(&f.store, &alone, TaskIntent::Done);

    let just_now = Tidy::MergedBefore("2000".into());
    assert_eq!(f.wt.drop_build_output(&just_now).await.unwrap(), 0);
    assert_eq!(f.wt.drop_build_output(&later()).await.unwrap(), 1);
    assert!(!dir.join("web/.next").exists());
    for kept in ["web/node_modules/p/index.js", "dist/a.js", ".env", "dev.db"] {
        assert!(dir.join(kept).exists(), "{kept}");
    }
    assert!(alone_dir.join("rust/target/debug/app").exists());
    assert!(!f.wt.going().exists());
}

#[tokio::test]
async fn a_subtask_opened_again_is_left_alone_until_it_is_done_again() {
    let f = fx();
    let root = create(&f.store, json!({"title": "root"})).id;
    f.wt.ensure(&root).await.unwrap();
    let (id, dir) = merged_site(&f, &root, "a").await;
    assert_eq!(f.wt.drop_build_output(&later()).await.unwrap(), 1);

    f.rt.clock.advance(60_000);
    set_intent(&f.store, &id, TaskIntent::Todo);
    let build = || {
        std::fs::create_dir_all(dir.join("web/.next")).unwrap();
        std::fs::write(dir.join("web/.next/BUILD_ID"), "y").unwrap();
    };
    build();
    assert_eq!(f.wt.drop_build_output(&later()).await.unwrap(), 0);
    // It works where it did, with its branch and what it had installed.
    let again = f.wt.ensure(&id).await.unwrap();
    assert!(!again.created && dir.join("web/node_modules/p/index.js").exists());
    commit_file(&dir, "more.txt", "more");
    set_intent(&f.store, &id, TaskIntent::Done);
    f.wt.integrate(&root).await.unwrap();
    assert_eq!(f.wt.drop_build_output(&later()).await.unwrap(), 1);
}

#[tokio::test]
async fn a_preview_started_from_elsewhere_keeps_its_build() {
    let f = fx();
    let root = create(&f.store, json!({"title": "root"})).id;
    f.wt.ensure(&root).await.unwrap();
    let (_, dir) = merged_site(&f, &root, "a").await;
    let mut server = std::process::Command::new("sh")
        .args(["-c", "read end", "serve"])
        .arg(dir.join("web"))
        .current_dir("/")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    assert_eq!(f.wt.drop_build_output(&later()).await.unwrap(), 0);
    assert!(dir.join("web/.next/BUILD_ID").exists());
    server.kill().unwrap();
    server.wait().unwrap();
    assert_eq!(f.wt.drop_build_output(&later()).await.unwrap(), 1);
}

/// `uv venv` and `virtualenv` mark what they make as a cache, and it held all a subtask had
/// installed (exploratory, 12/25).
#[tokio::test]
async fn an_installed_python_environment_is_no_build_output() {
    let f = fx();
    let root = create(&f.store, json!({"title": "root"})).id;
    f.wt.ensure(&root).await.unwrap();
    let (_, dir) = merged_site(&f, &root, "a").await;
    // direnv marks the folder around its environments.
    for (marked, env) in [("api/.venv", ""), (".direnv", "python-3.14")] {
        let env = dir.join(marked).join(env);
        std::fs::create_dir_all(env.join("lib")).unwrap();
        std::fs::write(env.join("pyvenv.cfg"), "home = /usr/bin").unwrap();
        std::fs::write(dir.join(marked).join(TAG), SIGNATURE).unwrap();
    }
    std::fs::create_dir_all(dir.join(".ruff_cache")).unwrap();
    std::fs::write(dir.join(".ruff_cache").join(TAG), SIGNATURE).unwrap();
    let ignored = ".next\n.venv/\n.direnv/\n.ruff_cache/\n";
    std::fs::write(dir.join(".gitignore"), ignored).unwrap();
    // A link to a build of the person's is none of ours.
    let person = tempfile::tempdir().unwrap();
    std::fs::write(person.path().join("BUILD_ID"), "x").unwrap();
    std::os::unix::fs::symlink(person.path(), dir.join(".next")).unwrap();

    f.wt.drop_build_output(&later()).await.unwrap();
    assert!(!dir.join("web/.next").exists(), "the build goes");
    assert!(!dir.join(".ruff_cache").exists(), "a real cache goes");
    assert!(person.path().join("BUILD_ID").exists());
    assert!(dir.join(".direnv/python-3.14/pyvenv.cfg").exists());
    assert!(dir.join("api/.venv/pyvenv.cfg").exists());
}
