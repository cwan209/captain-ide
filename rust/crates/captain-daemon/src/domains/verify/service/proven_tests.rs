use std::path::Path;
use std::sync::Arc;

use captain_adapters::{CheckCall, CheckEnd};
use captain_core::{Run, RunRole};
use serde_json::json;

use super::super::tests::{started, task, until};
use super::end_of;
use crate::run_control::CheckSeen;
use crate::testkit::{Harness, commit_file, live_run};

pub(in super::super) struct Seen {
    pub h: Harness,
    pub id: String,
    pub worker: Run,
}

const NONE: &str = "Quoll has no record of any.";

async fn work() -> Seen {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    seen(h, id).await
}

/// A worker on task `id`.
pub(in super::super) async fn seen(h: Harness, id: String) -> Seen {
    let mut worker = live_run(&h.store, Some(&id), RunRole::Worker);
    worker.cwd = h.domains.worktrees.ensure(&id).await.unwrap().path;
    Seen { h, id, worker }
}

impl Seen {
    fn emit(&self, command: &str, end: Option<CheckEnd>) {
        // What the adapter makes of `cd <dir> && …`; its own tests have the rest.
        let place = command
            .strip_prefix("cd ")
            .and_then(|c| c.split_whitespace().next());
        self.h.rt.bus.emit(&CheckSeen {
            run: self.worker.clone(),
            call: CheckCall {
                key: "u1".into(),
                command: command.into(),
                places: vec![Path::new(&self.worker.cwd).join(place.unwrap_or("."))],
                again: Some(command.split(" | ").next().unwrap().to_owned()),
                dir: self.worker.cwd.clone().into(),
                tests: command.contains("test"),
                edits: command.starts_with("sed "),
                end,
            },
        });
    }

    /// `during`: what happens to the files while the command runs.
    pub async fn runs(&self, command: &str, ok: bool, sure: bool, during: impl FnOnce(&str)) {
        self.emit(command, None);
        // Its look at the files is git's, on another thread.
        let looked = || {
            let started = self.h.domains.verify.proven.started.lock().unwrap();
            started.values().all(|r| r.files.is_finished())
        };
        until(looked).await;
        during(&self.worker.cwd);
        let output = "41 tests\nall fine\n".to_owned();
        // What takes in the end of a check holds on to it, for as long as git takes.
        let holders = || Arc::strong_count(&self.h.domains.verify.proven);
        let before = holders();
        self.emit(command, Some(CheckEnd { ok, sure, output }));
        until(|| holders() <= before).await;
    }

    async fn brief(&self) -> String {
        self.h.ok("task.verify", json!({"id": self.id})).await;
        started(&self.h).pop().unwrap().brief
    }
}

fn write(dir: &str, text: &str) {
    std::fs::write(Path::new(dir).join("a.txt"), text).unwrap();
}

#[tokio::test]
async fn tests_that_passed_on_these_files_are_not_run_again() {
    let s = work().await;
    write(&s.worker.cwd, "new\n");
    s.runs("make test", true, true, |_| ()).await;
    s.runs("make lint | tail", true, false, |_| ()).await;
    // The usual order: test, then commit what was tested.
    commit_file(s.worker.cwd.as_ref(), "a.txt", "new\n");
    let brief = s.brief().await;
    assert!(
        brief.contains("- `make test`: passed (exit code 0), 0 s. The end"),
        "{brief}"
    );
    assert!(brief.contains("- `make lint | tail`: ended, but the way it was run hides"));
    assert!(brief.contains("  all fine\n"));
    let history =
        s.h.ok("task.history", json!({"id": s.id}))
            .await
            .to_string();
    assert!(history.contains("Quoll itself saw these checks end"));
    assert!(history.contains("with uncommitted work"));
}

#[tokio::test]
async fn a_file_changed_since_or_meanwhile_leaves_nothing_proven() {
    let s = work().await;
    s.runs("make test", true, true, |_| ()).await;
    commit_file(s.worker.cwd.as_ref(), "a.txt", "changed since\n");
    s.runs("make lint", true, true, |dir| write(dir, "fixed by it\n"))
        .await;
    let brief = s.brief().await;
    assert!(brief.contains(NONE), "{brief}");
}

#[tokio::test]
async fn tests_that_passed_on_a_copy_prove_nothing() {
    let s = work().await;
    let copy = tempfile::tempdir().unwrap();
    let inner = Path::new(&s.worker.cwd).join("base");
    std::fs::create_dir_all(inner.join(".git")).unwrap();
    std::fs::create_dir_all(Path::new(&s.worker.cwd).join("app")).unwrap();
    let elsewhere = format!("cd {} && make test", copy.path().display());
    for command in [elsewhere.as_str(), "cd base && make test"] {
        s.runs(command, true, true, |_| ()).await;
    }
    s.runs("cd app && make lint", true, true, |_| ()).await;
    let brief = s.brief().await;
    assert!(brief.contains("`cd app && make lint`: passed"), "{brief}");
    assert!(!brief.contains("make test"), "{brief}");
}

#[tokio::test]
async fn tests_after_an_edit_in_the_same_line_ran_on_the_files_it_left() {
    let s = work().await;
    let line = "sed -i s/a/b/ a.txt && make test";
    s.runs(line, true, true, |dir| write(dir, "edited\n")).await;
    let brief = s.brief().await;
    assert!(brief.contains(&format!("- `{line}`: passed")), "{brief}");
}

#[tokio::test]
async fn an_edit_that_failed_is_no_failed_test() {
    let s = work().await;
    let line = "sed -i s/a/b/ a.txt && make test";
    s.runs(line, true, true, |_| ()).await;
    s.runs(line, false, true, |_| ()).await;
    let brief = s.brief().await;
    assert!(brief.contains(NONE), "{brief}");
}

#[tokio::test]
async fn another_tasks_tests_count_on_the_very_same_files() {
    let s = work().await;
    write(&s.worker.cwd, "new\n");
    s.runs("make test", true, true, |_| ()).await;
    let parent = task(&s.h).await;
    let dir = s.h.domains.worktrees.ensure(&parent).await.unwrap().path;
    let brief = async || {
        s.h.ok("task.verify", json!({"id": parent})).await;
        started(&s.h).pop().unwrap().brief
    };
    write(&dir, "new\n");
    let same = brief().await;
    assert!(same.contains("- `make test`: passed"), "{same}");
}

#[tokio::test]
async fn the_last_run_of_a_check_counts() {
    let s = work().await;
    s.runs("make test", true, true, |_| ()).await;
    s.runs("make test", false, true, |_| ()).await;
    let brief = s.brief().await;
    assert!(brief.contains("- `make test`: failed, 0 s"), "{brief}");
    assert!(!brief.contains("passed (exit code 0)"));
}

#[test]
fn only_the_end_of_a_long_output_is_kept() {
    assert_eq!(end_of("a\n\nb\nc\n", 2), "b\nc");
    assert_eq!(end_of(&"é".repeat(2_000), 2).chars().count(), 1_500);
}
