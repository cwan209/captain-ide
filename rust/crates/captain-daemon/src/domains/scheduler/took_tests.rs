use captain_core::domains::run_activity::ActivityParams;
use captain_core::domains::runs::TransitionParams;
use captain_core::{Confidence, RunRole, RunState, TaskIntent};
use serde_json::json;

use super::*;
use crate::testkit::{Harness, commit_file, create, live_run, set_intent};

pub(in super::super) fn at_work(h: &Harness, run: &str, state: RunState, after_min: i64) {
    signalled(h, run, state, after_min, None);
}

fn signalled(h: &Harness, run: &str, state: RunState, after_min: i64, signal: Option<&str>) {
    h.rt.clock.advance(after_min * MINUTE);
    let p = TransitionParams {
        id: run.to_owned(),
        to: state,
        confidence: Confidence::Certain,
        signal: signal.map(str::to_owned),
        exit_code: None,
    };
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap();
}

async fn task(h: &Harness, title: &str, parent: Option<&str>, size: Option<&str>) -> String {
    let mut p = json!({"title": title, "brief": "b", "acceptance": "a", "phase": "approved"});
    if let Some(parent) = parent {
        p["parentId"] = json!(parent);
    }
    if let Some(size) = size {
        p["size"] = json!(size);
    }
    let t = h.ok("task.create", p).await;
    t["task"]["id"].as_str().unwrap().to_owned()
}

/// A worker that worked `minutes`, waited an hour for the person in between, and is done.
async fn done(h: &Harness, title: &str, parent: &str, size: Option<&str>, minutes: i64) -> String {
    let id = task(h, title, Some(parent), size).await;
    let run = live_run(&h.store, Some(&id), RunRole::Worker).id;
    at_work(h, &run, RunState::Working, 1);
    at_work(h, &run, RunState::WaitingPermission, minutes - 1);
    at_work(h, &run, RunState::Working, 60);
    at_work(h, &run, RunState::Idle, 1);
    set_intent(&h.store, &id, TaskIntent::Done);
    id
}

#[tokio::test]
async fn a_task_took_the_time_its_agent_was_at_work() {
    let h = Harness::new(true).await;
    let root = task(&h, "root", None, None).await;
    let id = done(&h, "Login", &root, Some("M"), 31).await;
    let now = h.rt.clock.now_ms() + 90 * MINUTE;
    let t = h.store.query(|c| took(c, &c.task_get(&id)?.task.task, now));
    assert_eq!(
        t.unwrap().unwrap().said(),
        "31 min of work; estimated M (up to 20 min)"
    );
    let none = h
        .store
        .query(|c| took(c, &c.task_get(&root)?.task.task, now));
    assert_eq!(none.unwrap(), None, "nobody worked on it");
}

#[tokio::test]
async fn a_command_in_the_background_is_work_and_the_check_is_not() {
    let h = Harness::new(true).await;
    let root = task(&h, "root", None, None).await;
    let id = task(&h, "Build", Some(&root), Some("S")).await;
    let run = live_run(&h.store, Some(&id), RunRole::Worker).id;
    let minutes = || {
        let now = h.rt.clock.now_ms();
        let t = h.store.query(|c| took(c, &c.task_get(&id)?.task.task, now));
        t.unwrap().unwrap().minutes
    };
    let build = Some("hook:Stop:background");
    at_work(&h, &run, RunState::Working, 0);
    signalled(&h, &run, RunState::Idle, 1, build);
    at_work(&h, &run, RunState::Working, 18);
    assert_eq!(minutes(), 19);
    // Handed over with a server left running, and sent back an hour later.
    h.rt.clock.advance(MINUTE);
    set_intent(&h.store, &id, TaskIntent::Verify);
    signalled(&h, &run, RunState::Idle, 0, build);
    at_work(&h, &run, RunState::Working, 60);
    signalled(&h, &run, RunState::Idle, 2, Some("hook:Stop"));
    at_work(&h, &run, RunState::Working, 30);
    assert_eq!(minutes(), 22);
}

/// A night asleep in the middle of a turn, and one switched off, were eight hours of work each.
#[tokio::test]
async fn a_night_without_the_computer_is_no_work() {
    let h = Harness::new(true).await;
    let id = task(&h, "Login", None, None).await;
    let minutes = || {
        let now = h.rt.clock.now_ms();
        let t = h.store.query(|c| took(c, &c.task_get(&id)?.task.task, now));
        t.unwrap().unwrap().minutes
    };
    let step = |run: &str, after_min: i64| {
        h.rt.clock.advance(after_min * MINUTE);
        let p = ActivityParams {
            id: run.to_owned(),
            activity: None,
        };
        h.store
            .command_as("system", |c, ctx| c.run_activity_changed(ctx, &p))
            .unwrap();
    };
    let run = live_run(&h.store, Some(&id), RunRole::Worker).id;
    at_work(&h, &run, RunState::Working, 0);
    step(&run, 5);
    step(&run, 8 * 60);
    step(&run, 2);
    assert_eq!(minutes(), 7);
    let restart = Some("reconciler:daemon_restart");
    signalled(&h, &run, RunState::Interrupted, 8 * 60, restart);
    assert_eq!(minutes(), 7);
    let next = live_run(&h.store, Some(&id), RunRole::Worker).id;
    at_work(&h, &next, RunState::Working, 0);
    at_work(&h, &next, RunState::Idle, 3);
    assert_eq!(minutes(), 10);
}

#[tokio::test]
async fn a_leader_reads_what_finished_tasks_took() {
    let h = Harness::new(true).await;
    let root = task(&h, "root", None, None).await;
    let brief = |root: &str| sized_brief(&h.rt, &h.store, "Build it", root, true);
    assert!(!brief(&root).contains("What finished tasks took"));
    done(&h, "Login", &root, Some("S"), 12).await;
    done(&h, "Search", &root, Some("M"), 9).await;
    done(&h, "Export", &root, None, 7).await;
    let b = brief(&root);
    assert!(
        b.contains("The last ones in this repository, newest first"),
        "{b}"
    );
    assert!(b.contains("Of the 2 with an estimate, 1 took longer than it."));
    let (export, login) = (b.find("\"Export\": 7 min"), b.find("\"Login\": 12 min"));
    assert!(export.unwrap() < login.unwrap());

    // A tree without a repository has none of its own yet.
    let other = create(&h.store, json!({"title": "o", "noRepo": true})).id;
    assert!(brief(&other).contains("The last ones here and in other repositories"));
}

#[tokio::test]
async fn a_workers_lines_are_written_down_before_its_work_is_merged() {
    let h = Harness::new(true).await;
    let root = task(&h, "root", None, None).await;
    h.domains.worktrees.ensure(&root).await.unwrap();
    let id = task(&h, "Login", Some(&root), None).await;
    let run = live_run(&h.store, Some(&id), RunRole::Worker).id;
    let wt = h.domains.worktrees.ensure(&id).await.unwrap();
    commit_file(std::path::Path::new(&wt.path), "a.txt", "1\n2\n3\n");
    let stat = || h.store.query(|c| c.run_get(&run)).unwrap().run.diff_stat;
    h.domains.measured.measure(&id).await.unwrap();
    assert_eq!(stat().as_deref(), Some("+3 −0 lines in 1 file"));
    // Merged, git says that nothing is its own any more.
    h.domains.worktrees.scan_commits(&id, None).await.unwrap();
    set_intent(&h.store, &id, TaskIntent::Done);
    let next = task(&h, "Next", Some(&root), None).await;
    h.domains.worktrees.ensure(&next).await.unwrap();
    let rec = h.store.query(|c| c.worktree_for_task(&id)).unwrap();
    assert!(rec.unwrap().merged_sha.is_some());
    h.domains.measured.measure(&id).await.unwrap();
    assert_eq!(stat().as_deref(), Some("+3 −0 lines in 1 file"));
}
