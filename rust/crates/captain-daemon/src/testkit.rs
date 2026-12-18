//! Fixtures for unit tests of the domains: a runtime, a store over an in-memory core, git repos.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::missing_panics_doc)]

use std::path::Path;
use std::process::Command;
use std::sync::Arc;

use captain_core::domains::tasks::{TaskPatch, UpdateParams};
use captain_core::{Core, Task, TaskCreateParams, TaskIntent};

use crate::caller::UserKey;
use crate::clock::Clock;
use crate::config::DaemonConfig;
use crate::runtime::Runtime;
use crate::store::Store;

pub fn runtime_at(home: &Path) -> Arc<Runtime> {
    let cfg = DaemonConfig::from_vars(
        [
            (
                "CAPTAIN_HOME".to_owned(),
                home.to_string_lossy().into_owned(),
            ),
            ("CAPTAIN_TEST".to_owned(), "1".to_owned()),
        ],
        Path::new("/"),
    )
    .unwrap();
    Runtime::with_key(
        cfg,
        Clock::fixed(1_797_000_000_000),
        UserKey::from_secret("k"),
    )
}

pub fn runtime() -> Arc<Runtime> {
    runtime_at(Path::new("/tmp/captain-unit-test"))
}

pub fn store(rt: &Arc<Runtime>) -> Arc<Store> {
    Store::new(Core::open_in_memory().unwrap(), Arc::clone(rt))
}

pub fn create(store: &Store, v: serde_json::Value) -> Task {
    let p: TaskCreateParams = serde_json::from_value(v).unwrap();
    store
        .command_as("user", |c, ctx| c.task_create(ctx, &p))
        .unwrap()
        .task
}

pub fn set_intent(store: &Store, id: &str, intent: TaskIntent) -> Task {
    let t = store.query(|c| c.task_get(id)).unwrap().task.task;
    let p = UpdateParams {
        id: id.to_owned(),
        expect_version: t.version,
        patch: TaskPatch {
            intent: Some(intent),
            ..TaskPatch::default()
        },
    };
    store
        .command_as("user", |c, ctx| c.task_update(ctx, &p))
        .unwrap()
        .task
}

/// `git` in `dir` with a fixed identity, panicking on failure.
pub fn sh_git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

/// A repository on `main` with one commit holding `README.md`.
pub fn init_repo(dir: &Path) {
    std::fs::create_dir_all(dir).unwrap();
    sh_git(dir, &["init", "-q", "-b", "main"]);
    std::fs::write(dir.join("README.md"), "hello\n").unwrap();
    sh_git(dir, &["add", "."]);
    sh_git(dir, &["commit", "-q", "-m", "init"]);
}

/// Commit `content` to `file` in `dir`.
pub fn commit_file(dir: &Path, file: &str, content: &str) {
    std::fs::write(dir.join(file), content).unwrap();
    sh_git(dir, &["add", "."]);
    sh_git(dir, &["commit", "-q", "-m", &format!("edit {file}")]);
}
