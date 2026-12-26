//! What a worker does while its task is being checked.

use std::path::Path;
use std::process::Command;

use captain_core::{RunRole, TaskIntent, VerdictResult};
use serde_json::json;

use super::super::tests::{asks, config, intent, record, task, until};
use super::*;
use crate::testkit::{Harness, RunCall, live_run, settle};

/// A task being checked, its worker, its verifier and its worktree.
struct Checked {
    h: Harness,
    id: String,
    worker: String,
    verifier: String,
    dir: String,
}

fn state(h: &Harness, run: &str, to: &str) {
    let p = json!({"id": run, "to": to, "confidence": "certain", "signal": "hook"});
    let p = serde_json::from_value(p).unwrap();
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap();
}

async fn hand_over(h: &Harness, id: &str) {
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    let p = json!({"id": id, "expectVersion": v, "patch": {"intent": "verify"}});
    h.ok("task.update", p).await;
}

async fn checked() -> Checked {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let worker = live_run(&h.store, Some(&id), RunRole::Worker).id;
    let dir = h.domains.worktrees.ensure(&id).await.unwrap().path;
    state(&h, &worker, "working");
    hand_over(&h, &id).await;
    state(&h, &worker, "idle");
    let out = h.ok("task.verify", json!({"id": id})).await;
    let verifier = out["verifierRunId"].as_str().unwrap().to_owned();
    Checked {
        h,
        id,
        worker,
        verifier,
        dir,
    }
}

fn commit(dir: &str, file: &str) {
    std::fs::write(Path::new(dir).join(file), "x").unwrap();
    for args in [
        vec!["add", "-A"],
        vec![
            "-c",
            "user.name=a",
            "-c",
            "user.email=a@example.com",
            "commit",
            "-qm",
            file,
        ],
    ] {
        let mut git = Command::new("git");
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("GIT_") {
                git.env_remove(k);
            }
        }
        assert!(git.args(args).current_dir(dir).status().unwrap().success());
    }
}

impl Checked {
    async fn passes(&self) {
        let v = json!({"result": "pass", "passed": 1, "total": 1, "summary": "ok"});
        record(&self.h, &self.verifier, &self.id, v).await;
    }

    fn told(&self) -> bool {
        self.h.runs.calls().iter().any(
            |c| matches!(c, RunCall::Send(id, t) if *id == self.worker && t.contains("hand it over again")),
        )
    }
}

/// Luke 12/24: "done?" typed while the task was checked.
#[tokio::test]
async fn a_question_leaves_the_check_and_its_pass_waits_for_the_answer() {
    let c = checked().await;
    c.h.domains.verify.person_spoke_to_worker(&c.id);
    state(&c.h, &c.worker, "working");
    c.passes().await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(intent(&c.h, &c.id), TaskIntent::Verify, "still answering");
    state(&c.h, &c.worker, "idle");
    until(|| intent(&c.h, &c.id) == TaskIntent::Done).await;
    assert_eq!(intent(&c.h, &c.id), TaskIntent::Done);
    assert!(!c.told());
}

/// Enter is pressed and Claude has not said yet that it took the prompt.
#[tokio::test]
async fn a_pass_that_comes_right_after_the_words_waits_for_the_turn() {
    let c = checked().await;
    c.h.domains.verify.person_spoke_to_worker(&c.id);
    c.passes().await;
    tokio::time::sleep(Duration::from_millis(700)).await;
    assert_eq!(intent(&c.h, &c.id), TaskIntent::Verify);
    state(&c.h, &c.worker, "working");
    commit(&c.dir, "more.txt");
    state(&c.h, &c.worker, "idle");
    until(|| intent(&c.h, &c.id) == TaskIntent::Todo).await;
    assert_eq!(
        intent(&c.h, &c.id),
        TaskIntent::Todo,
        "that commit is unchecked"
    );
}

#[tokio::test]
async fn a_commit_or_an_edit_in_the_answer_ends_the_check_without_a_card() {
    for committed in [true, false] {
        let c = checked().await;
        c.h.domains.verify.person_spoke_to_worker(&c.id);
        state(&c.h, &c.worker, "working");
        if committed {
            commit(&c.dir, "more.txt");
        } else {
            std::fs::write(Path::new(&c.dir).join("more.txt"), "x").unwrap();
        }
        state(&c.h, &c.worker, "idle");
        c.passes().await;
        until(|| c.told()).await;
        assert!(c.told(), "committed: {committed}");
        assert_eq!(intent(&c.h, &c.id), TaskIntent::Todo);
        assert!(asks(&c.h, &c.id).is_empty());
        assert!(Path::new(&c.dir).join("more.txt").exists());
    }
}

/// The commands looked at work that had moved on when they were through.
#[tokio::test]
async fn a_commit_during_the_verify_commands_has_them_run_again() {
    let h = Harness::new(true).await;
    // The first round takes long enough for the commit, and fails without it.
    let command = "test -e more.txt || { sleep 1; exit 1; }";
    config(&h, &json!({"verify": {"commands": [command]}}));
    let id = task(&h).await;
    let dir = h.domains.worktrees.ensure(&id).await.unwrap().path;
    hand_over(&h, &id).await;
    let verify = h.ok("task.verify", json!({"id": id}));
    let more = async {
        until(|| h.domains.verify.is_checking(&id)).await;
        tokio::time::sleep(Duration::from_millis(500)).await;
        commit(&dir, "more.txt");
    };
    tokio::join!(verify, more);
    settle().await;
    let verdicts = h.store.query(|c| c.verdict_list(&id)).unwrap();
    assert_eq!(verdicts.len(), 1, "{verdicts:?}");
    assert_eq!(verdicts[0].result, VerdictResult::Pass, "{verdicts:?}");
}

/// #670: the worker took a new brief, committed during the check and went idle before the
/// verdict; only its new turn tells its change from the verifier's.
#[tokio::test]
async fn a_new_worker_turn_during_the_check_is_seen_but_the_handover_turn_end_is_not() {
    let h = Harness::new(true).await;
    let task = h
        .ok(
            "task.create",
            serde_json::json!({"title": "t", "brief": "b"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run = live_run(&h.store, Some(&task), RunRole::Worker).id;
    let to = |state: &str| {
        let p: captain_core::domains::runs::TransitionParams = serde_json::from_value(
            serde_json::json!({"id": run, "to": state, "confidence": "certain", "signal": "hook"}),
        )
        .unwrap();
        h.store
            .command_as("system", |c, ctx| c.run_transition(ctx, &p))
            .unwrap();
    };
    to("working");
    let v = &h.domains.verify;
    let seq = h.store.query(captain_core::Core::last_seq).unwrap();
    to("idle");
    assert!(
        !v.turned_since(&run, seq),
        "the handover turn ending is no new turn"
    );
    to("working");
    to("idle");
    assert!(v.turned_since(&run, seq));
}

#[test]
fn words_just_before_or_during_the_check_count() {
    let started = Instant::now();
    assert!(spoke_near(started, started));
    assert!(spoke_near(started + Duration::from_secs(5), started));
    if let Some(t) = started.checked_sub(Duration::from_secs(1)) {
        assert!(spoke_near(t, started));
    }
    if let Some(t) = started.checked_sub(Duration::from_secs(600)) {
        assert!(!spoke_near(t, started));
    }
}

/// The subtasks of a tree without a repository work in one folder.
#[tokio::test]
async fn a_neighbours_file_in_the_shared_folder_voids_no_check() {
    for neighbour in ["works", "ended", "idle", "verifier"] {
        let h = Harness::new(false).await;
        let made = json!({"title": "trip", "brief": "b", "acceptance": "1. a", "noRepo": true});
        let root = h.ok("task.create", made).await["task"]["id"].clone();
        let mut ids = Vec::new();
        for title in ["route", "budget"] {
            let p = json!({"title": title, "brief": "b", "acceptance": "1. a", "parentId": root});
            let id = h.ok("task.create", p).await["task"]["id"].clone();
            ids.push(id.as_str().unwrap().to_owned());
        }
        let role = if neighbour == "verifier" {
            RunRole::Verifier
        } else {
            RunRole::Worker
        };
        let worker = live_run(&h.store, Some(&ids[0]), RunRole::Worker).id;
        let other = live_run(&h.store, Some(&ids[1]), role).id;
        for run in [&worker, &other] {
            state(&h, run, "working");
        }
        if neighbour == "idle" {
            state(&h, &other, "idle");
        }
        let dir = h.domains.worktrees.place(&ids[0]).await.unwrap();
        hand_over(&h, &ids[0]).await;
        state(&h, &worker, "idle");
        let out = h.ok("task.verify", json!({"id": ids[0]})).await;
        let verifier = out["verifierRunId"].as_str().unwrap().to_owned();
        std::fs::write(Path::new(dir.path()).join("budget.csv"), "x").unwrap();
        if neighbour == "ended" {
            state(&h, &other, "idle");
        }
        let v = json!({"result": "pass", "passed": 1, "total": 1, "summary": "ok"});
        record(&h, &verifier, &ids[0], v).await;
        let counts = ["works", "ended"].contains(&neighbour);
        until(|| intent(&h, &ids[0]) == TaskIntent::Done || !asks(&h, &ids[0]).is_empty()).await;
        let done = intent(&h, &ids[0]) == TaskIntent::Done;
        assert_eq!(done, counts, "{neighbour}");
        assert_eq!(asks(&h, &ids[0]).is_empty(), counts, "{neighbour}");
        if !counts {
            assert!(
                !asks(&h, &ids[0])[0].body.contains("git status"),
                "{neighbour}"
            );
        }
    }
}
