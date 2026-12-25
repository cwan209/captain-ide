use super::*;
use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, settle};
use captain_core::{AskKind, AskListParams, AskState};
use serde_json::json;

fn starts(h: &Harness) -> Vec<StartRunRequest> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Start(r) => Some(r),
            _ => None,
        })
        .collect()
}

fn sent(h: &Harness) -> Vec<(String, String)> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Send(to, t) => Some((to, t)),
            _ => None,
        })
        .collect()
}

fn open_asks(h: &Harness, task: &str) -> Vec<captain_core::Ask> {
    h.store
        .query(|c| {
            c.ask_list(&AskListParams {
                task_id: Some(task.to_owned()),
                state: Some(AskState::Open),
                ..AskListParams::default()
            })
        })
        .unwrap()
        .items
}

/// An approved plan: a root with two subtasks, the second after the first.
async fn plan(h: &Harness) -> (String, String, String) {
    let id = |v: serde_json::Value| v["task"]["id"].as_str().unwrap().to_owned();
    let root = id(h
        .ok(
            "task.create",
            json!({"title": "root", "brief": "b", "acceptance": "a", "phase": "draft"}),
        )
        .await);
    let a = id(h
            .ok(
                "task.create",
                json!({"title": "a", "brief": "b", "acceptance": "a", "parentId": root, "phase": "draft"}),
            )
            .await);
    let b = id(h
            .ok(
                "task.create",
                json!({"title": "b", "brief": "b", "acceptance": "a", "parentId": root, "phase": "draft"}),
            )
            .await);
    h.ok("task.addDep", json!({"blockerId": a, "blockedId": b}))
        .await;
    let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
    h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
        .await;
    (root, a, b)
}

fn scheduler(h: &Harness, max_workers: usize) -> Arc<Scheduler> {
    Scheduler::new(
        Arc::clone(&h.rt),
        Arc::clone(&h.store),
        Arc::new(Leaders::new(Arc::clone(&h.rt), Arc::clone(&h.store), None)),
        None,
        SchedulerConfig {
            enabled: true,
            max_workers,
            settle: Duration::from_millis(10),
        },
    )
}

#[tokio::test]
async fn a_pass_starts_the_leader_and_the_ready_leaf_once() {
    let h = Harness::new(true).await;
    let (root, a, _) = plan(&h).await;
    let s = scheduler(&h, 3);
    s.pass().await;
    let st = starts(&h);
    assert_eq!(st.len(), 2, "{st:?}");
    assert_eq!(st[0].role, RunRole::Leader);
    assert_eq!(st[0].task_id.as_deref(), Some(root.as_str()));
    assert!(st[0].brief.contains("## You lead this task"));
    assert!(
        st[0]
            .brief
            .contains(&format!("--parent {root} --phase draft"))
    );
    assert_eq!(st[1].role, RunRole::Worker);
    assert_eq!(st[1].task_id.as_deref(), Some(a.as_str()));
    // Only a run started by hand was told so; what the next task needed was never noted (12/25).
    assert!(st[1].brief.contains("## What waits on this\n\n- b\n"));
    let led = h.store.query(|c| c.task_get(&root)).unwrap().task.task;
    assert!(led.leader_run_id.is_some());
    // Started once: the leaf has a run now, the leader is recorded.
    s.pass().await;
    assert_eq!(starts(&h).len(), 2);
}

#[tokio::test]
async fn no_free_slot_no_start() {
    let h = Harness::new(true).await;
    plan(&h).await;
    let s = scheduler(&h, 1);
    assert_eq!(s.pick().unwrap().len(), 1);
    let other = h.ok("task.create", json!({"title": "by hand"})).await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.agent(RunRole::Worker, Some(&other));
    assert!(s.pick().unwrap().is_empty());
}

#[tokio::test]
async fn start_failures_are_told_once_and_block_until_the_task_changes() {
    let h = Harness::new(true).await;
    let (_, a, _) = plan(&h).await;
    let task = h.store.query(|c| c.task_get(&a)).unwrap().task.task;
    let err = CaptainError::new(captain_protocol::ErrorCode::Validation, "no repository")
        .with_hint("capi task set --repo");
    // The daemon's own stop is not the task's failure.
    for e in [&crate::run_control::stopping(), &err, &err] {
        raise_start_failure(&h.store, &a, &task.title, &task.updated_at, "", e).unwrap();
    }
    let asks = open_asks(&h, &a);
    assert_eq!(asks.len(), 1);
    assert_eq!(
        asks[0].body,
        "Quoll could not start \"a\": no repository. Fix: capi task set --repo. Fix it and change the task (or start it by hand); Quoll tries again only then, or after a daemon restart."
    );
    assert!(
        scheduler(&h, 3)
            .pick()
            .unwrap()
            .iter()
            .all(|n| n.task.id != a)
    );
    // The ask says that a restart tries again.
    let blocked = |started: &str| {
        h.store
            .query(|c| super::stuck::start_blocked(c, &a, &task.updated_at, started))
            .unwrap()
    };
    assert!(blocked(&asks[0].created_at));
    assert!(!blocked("2999-01-01T00:00:00.000Z"));
    // Something else is in the way now: the one ask says so.
    let other = CaptainError::new(captain_protocol::ErrorCode::Validation, "no such model");
    raise_start_failure(&h.store, &a, &task.title, &task.updated_at, "", &other).unwrap();
    let asks = open_asks(&h, &a);
    assert_eq!(asks.len(), 1);
    assert!(asks[0].body.contains("no such model"));
    clear_start_failure(&h.store, &a).unwrap();
    assert!(open_asks(&h, &a).is_empty());
}

/// The card said to set the main task's repository right; done, the subtask waited for a restart.
#[tokio::test]
async fn a_subtask_that_failed_to_start_is_tried_again_once_its_main_task_changes() {
    let h = Harness::new(true).await;
    let (root, a, _) = plan(&h).await;
    let task = h.store.query(|c| c.task_get(&a)).unwrap().task.task;
    let err = CaptainError::new(captain_protocol::ErrorCode::Validation, "no repository");
    raise_start_failure(&h.store, &a, &task.title, &task.updated_at, "", &err).unwrap();
    let s = scheduler(&h, 3);
    let picked = || s.pick().unwrap().iter().any(|n| n.task.id == a);
    assert!(!picked());
    let version = h
        .store
        .query(|c| c.task_get(&root))
        .unwrap()
        .task
        .task
        .version;
    let set = json!({"id": root, "patch": {"title": "Root!"}, "expectVersion": version});
    h.rt.clock.advance(1);
    h.ok("task.update", set).await;
    assert!(picked());
}

#[tokio::test]
async fn the_leader_hears_news_and_a_done_tree_goes_to_it_to_verify() {
    let h = Harness::new(true).await;
    let (root, a, b) = plan(&h).await;
    let s = scheduler(&h, 3);
    s.pass().await;
    let leader = h
        .store
        .query(|c| c.task_get(&root))
        .unwrap()
        .task
        .task
        .leader_run_id
        .unwrap();
    for id in [&a, &b] {
        let worker = h.agent(RunRole::Worker, Some(id));
        let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
        h.call_as(
            &worker,
            "task.update",
            json!({"id": id, "expectVersion": v, "patch": {"intent": "done"}}),
            CallOptions::default(),
        )
        .await
        .unwrap();
    }
    let events: Vec<Arc<Value>> = crate::events::EventLog::read(&*h.store, 0)
        .unwrap()
        .into_iter()
        .map(|e| e.json)
        .collect();
    s.leaders.observe(&events).unwrap();
    for id in [&a, &b] {
        h.rt.joining.over(id).await;
    }
    s.pass().await;
    let to_leader: Vec<String> = sent(&h)
        .into_iter()
        .filter(|(to, _)| *to == leader)
        .map(|(_, t)| t)
        .collect();
    assert_eq!(to_leader.len(), 1, "{to_leader:?}");
    let news = &to_leader[0];
    assert!(
        news.starts_with("[capi] News in your tree \"root\":"),
        "{news}"
    );
    assert!(news.contains("\"a\" is now done."));
    assert!(news.contains("Every subtask is done or cancelled. Check the result against this task's acceptance, then set it to verify."));
    assert!(news.contains(&format!("- {a} \"a\": done")));
    assert!(news.contains("No open asks for you."));
}

/// It read a plain "is now blocked" as a problem to solve; it cannot undo the pause.
#[tokio::test]
async fn the_leader_leaves_a_subtask_captain_paused() {
    let h = Harness::new(true).await;
    let (_, a, _) = plan(&h).await;
    let s = scheduler(&h, 3);
    s.pass().await;
    let mark = h.store.query(captain_core::Core::last_seq).unwrap();
    let v = h.ok("task.get", json!({"id": a})).await["task"]["version"].clone();
    h.call_as(
        &h.agent(RunRole::Captain, None),
        "task.update",
        json!({"id": a, "expectVersion": v, "patch": {"intent": "blocked"}}),
        CallOptions::default(),
    )
    .await
    .unwrap();
    let events: Vec<Arc<Value>> =
        crate::events::EventLog::read(&*h.store, mark.try_into().unwrap())
            .unwrap()
            .into_iter()
            .map(|e| e.json)
            .collect();
    s.leaders.observe(&events).unwrap();
    s.pass().await;
    let heard = sent(&h)
        .into_iter()
        .any(|(_, t)| t.contains("\"a\" is now blocked. Quoll paused it: leave it"));
    assert!(heard);
}

#[tokio::test]
async fn the_leader_hears_what_was_built_on_a_subtask_opened_again() {
    let h = Harness::new(true).await;
    let (_, a, b) = plan(&h).await;
    let v = h.ok("task.get", json!({"id": b})).await["blockers"].clone();
    if v.as_array().is_none_or(Vec::is_empty) {
        h.ok("task.addDep", json!({"blockerId": a, "blockedId": b}))
            .await;
    }
    let s = scheduler(&h, 3);
    s.pass().await;
    let mark = h.store.query(captain_core::Core::last_seq).unwrap();
    for intent in ["done", "todo"] {
        let v = h.ok("task.get", json!({"id": a})).await["task"]["version"].clone();
        h.ok(
            "task.update",
            json!({"id": a, "expectVersion": v, "patch": {"intent": intent}}),
        )
        .await;
    }
    let events: Vec<Arc<Value>> =
        crate::events::EventLog::read(&*h.store, mark.try_into().unwrap())
            .unwrap()
            .into_iter()
            .map(|e| e.json)
            .collect();
    s.leaders.observe(&events).unwrap();
    s.pass().await;
    let news = sent(&h)
        .into_iter()
        .map(|(_, t)| t)
        .find(|t| t.contains("\"a\" is now todo."))
        .unwrap();
    assert!(
        news.contains("It was done and is worked on again; \"b\" (todo) built on it."),
        "{news}"
    );
}

#[tokio::test]
async fn a_finished_task_stops_its_worker_and_closes_agent_questions() {
    let h = Harness::new(true).await;
    let (_, a, _) = plan(&h).await;
    let worker = h.agent(RunRole::Worker, Some(&a));
    let wid = worker.run.clone().unwrap().id;
    h.call_as(
        &worker,
        "ask.create",
        json!({"body": "which?", "taskId": a, "routeTo": "user"}),
        CallOptions::default(),
    )
    .await
    .unwrap();
    let v = h.ok("task.get", json!({"id": a})).await["task"]["version"].clone();
    h.ok(
        "task.update",
        json!({"id": a, "expectVersion": v, "patch": {"intent": "done"}}),
    )
    .await;
    for _ in 0..50 {
        settle().await;
        if h.runs.calls().contains(&RunCall::Stop(wid.clone())) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(h.runs.calls().contains(&RunCall::Stop(wid)));
    assert!(open_asks(&h, &a).is_empty());
}

/// The run ended as a stop does (`FakeRuns` only records the stop).
fn stopped(h: &Harness, run: &str) {
    let p: captain_core::domains::runs::TransitionParams =
        serde_json::from_value(json!({"id": run, "to": "killed", "confidence": "certain"}))
            .unwrap();
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap();
}

#[tokio::test]
async fn the_leader_hears_who_stopped_a_worker() {
    let h = Harness::new(true).await;
    let (_, a, b) = plan(&h).await;
    let s = scheduler(&h, 3);
    s.pass().await;
    let [by_hand, died] = [&a, &b].map(|id| h.agent(RunRole::Worker, Some(id)).run.unwrap().id);
    *h.runs.stopped_by_person.lock().unwrap() = Some(by_hand.clone());
    for run in [&by_hand, &died] {
        stopped(&h, run);
    }
    let events = crate::events::EventLog::read(&*h.store, 0).unwrap();
    let events: Vec<Arc<Value>> = events.into_iter().map(|e| e.json).collect();
    s.leaders.observe(&events).unwrap();
    s.pass().await;
    let news: Vec<String> = sent(&h).into_iter().map(|(_, t)| t).collect();
    let line = |title: &str| {
        let of = format!("on \"{title}\" stopped (killed)");
        let mut lines = news.iter().flat_map(|t| t.lines());
        lines.find(|l| l.contains(&of)).unwrap().to_owned()
    };
    assert!(line("a").contains("do not start it again"), "{news:?}");
    assert!(!line("b").contains("The person"), "{news:?}");
}

/// #663: stopping runs alone did not hold a tree; blocking its root pauses it, todo resumes.
#[tokio::test]
async fn blocking_a_tree_pauses_it_and_todo_resumes_it() {
    let h = Harness::new(true).await;
    let (root, a, _) = plan(&h).await;
    // A second ready leaf waits for the one worker slot: a pause must hold it too.
    let c = h
            .ok(
                "task.create",
                json!({"title": "c", "brief": "b", "acceptance": "a", "parentId": root, "phase": "approved"}),
            )
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
    let s = scheduler(&h, 1);
    s.pass().await;
    let st = starts(&h);
    assert_eq!(st.len(), 2, "{st:?}");
    let set = |intent: &'static str| {
        let (h, root) = (&h, root.clone());
        async move {
            let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
            h.ok(
                "task.update",
                json!({"id": root, "expectVersion": v, "patch": {"intent": intent}}),
            )
            .await;
        }
    };
    set("blocked").await;
    let live: Vec<String> = h
        .store
        .query(captain_core::Core::runs_active)
        .unwrap()
        .into_iter()
        .map(|r| r.run.id)
        .collect();
    for _ in 0..50 {
        settle().await;
        let stops = h
            .runs
            .calls()
            .iter()
            .filter(|c| matches!(c, RunCall::Stop(_)))
            .count();
        if stops >= live.len() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    for id in &live {
        assert!(h.runs.calls().contains(&RunCall::Stop(id.clone())), "{id}");
        stopped(&h, id);
    }
    s.pass().await;
    assert_eq!(starts(&h).len(), 2, "paused: nothing starts");
    set("todo").await;
    s.pass().await;
    let st = starts(&h);
    assert_eq!(st.len(), 4, "{st:?}");
    assert_eq!(st[2].role, RunRole::Leader);
    assert!(
        [a.as_str(), c.as_str()].contains(&st[3].task_id.as_deref().unwrap_or_default()),
        "{st:?}"
    );
    s.pass().await;
    assert_eq!(starts(&h).len(), 4, "resumed once");
}

/// #663: cancelling a tree's root stops every worker and leader in it, not only its own. So does
/// marking it done with subtasks still open, and none of them starts any more.
#[tokio::test]
async fn ending_the_root_stops_every_run_in_its_tree() {
    for intent in ["cancelled", "done"] {
        let h = Harness::new(true).await;
        let (root, _, _) = plan(&h).await;
        let s = scheduler(&h, 2);
        s.pass().await;
        let live: Vec<String> = h
            .store
            .query(captain_core::Core::runs_active)
            .unwrap()
            .into_iter()
            .map(|r| r.run.id)
            .collect();
        assert!(live.len() >= 2, "{live:?}");
        let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
        h.ok(
            "task.update",
            json!({"id": root, "expectVersion": v, "patch": {"intent": intent}}),
        )
        .await;
        let before = starts(&h).len();
        for _ in 0..50 {
            settle().await;
            // The leader of a done root is the scheduler's to stop.
            s.pass().await;
            if live
                .iter()
                .all(|id| h.runs.calls().contains(&RunCall::Stop(id.clone())))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for id in &live {
            assert!(h.runs.calls().contains(&RunCall::Stop(id.clone())), "{id}");
        }
        for id in &live {
            stopped(&h, id);
        }
        s.pass().await;
        assert_eq!(starts(&h).len(), before, "{intent}");
    }
}

#[tokio::test]
async fn a_quiet_worker_is_reminded_once_then_reported() {
    let h = Harness::new(true).await;
    let (_, a, _) = plan(&h).await;
    let worker = h.agent(RunRole::Worker, Some(&a)).run.unwrap().id;
    let wh = &h.domains.worker_handover;
    wh.on_turn_ended(&worker, "done, committed").await.unwrap();
    assert!(sent(&h)[0].1.contains("is still todo"));
    wh.on_turn_ended(&worker, "done, committed").await.unwrap();
    let asks = open_asks(&h, &a);
    assert_eq!(asks[0].kind, AskKind::Stuck);
    assert!(asks[0].is_for(captain_protocol::AskReason::WorkerQuiet));
    assert!(asks[0].body.contains("ended its turn twice"));
    wh.on_turn_ended(&worker, "x").await.unwrap();
    assert_eq!(open_asks(&h, &a).len(), 1, "once per run");
}

#[tokio::test]
async fn a_main_task_worker_nobody_spoke_to_is_reminded_then_reported() {
    // Desktop dogfood #594: a 直接跑 task's worker logged its result and stopped for good.
    let h = Harness::new(true).await;
    let task = h
        .ok(
            "task.create",
            json!({"title": "solo", "brief": "b", "acceptance": "a"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let worker = h.agent(RunRole::Worker, Some(&task)).run.unwrap().id;
    let wh = &h.domains.worker_handover;
    wh.on_turn_ended(&worker, "Logged the count.")
        .await
        .unwrap();
    assert!(sent(&h)[0].1.contains("is still todo"));
    wh.on_turn_ended(&worker, "Logged the count.")
        .await
        .unwrap();
    let asks = open_asks(&h, &task);
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].route_to, "user");
}

#[tokio::test]
async fn a_main_task_worker_is_left_alone_until_the_person_denied_it_something() {
    let h = Harness::new(true).await;
    let task = h
        .ok(
            "task.create",
            json!({"title": "solo", "brief": "b", "acceptance": "a"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let worker = h.agent(RunRole::Worker, Some(&task)).run.unwrap().id;
    let wh = &h.domains.worker_handover;
    // A conversation in its terminal: quiet turns are normal.
    let said = captain_core::domains::tasks::LogParams {
        id: task.clone(),
        kind: "note".into(),
        text: format!(
            "{} worker {worker} (take-over): what about tests?",
            crate::domains::policies::typed_input::TYPED_MARK
        ),
    };
    h.store
        .command_as("user", |c, ctx| c.task_log(ctx, &said))
        .unwrap();
    wh.on_turn_ended(&worker, "Anything else?").await.unwrap();
    assert!(sent(&h).is_empty());
    let p = captain_core::CreateAskParams {
        body: "Write outside the worktree?".into(),
        task_id: Some(task.clone()),
        run_id: Some(worker.clone()),
        kind: Some(AskKind::Permission),
        route_to: Some("user".into()),
        ..Default::default()
    };
    let ask = h
        .store
        .command_as("system", |c, ctx| c.ask_create(ctx, &p))
        .unwrap()
        .ask
        .id;
    // Decided in the core: the fake agent here has no dialog waiting.
    let d = captain_core::domains::asks::DecideParams {
        id: ask,
        decision: captain_core::domains::asks::Decision::Deny,
        message: Some("not outside".into()),
        scope: None,
    };
    h.store
        .command_as("user", |c, ctx| c.ask_decide(ctx, &d))
        .unwrap();
    // Denied, it logs a note and stops (#251): reminded, then the person is asked.
    wh.on_turn_ended(&worker, "Logged a note.").await.unwrap();
    assert!(sent(&h)[0].1.contains("is still todo"));
    wh.on_turn_ended(&worker, "Logged a note.").await.unwrap();
    let asks = open_asks(&h, &task);
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].kind, AskKind::Stuck);
    assert_eq!(asks[0].route_to, "user");
}

#[tokio::test]
async fn a_leader_ending_on_a_question_files_it_for_the_person() {
    let h = Harness::new(true).await;
    let (root, _, _) = plan(&h).await;
    let leader = h.agent(RunRole::Leader, Some(&root)).run.unwrap().id;
    let lq = &h.domains.leader_questions;
    lq.on_turn_ended(&leader, "All set up.").await.unwrap();
    assert!(open_asks(&h, &root).is_empty());
    lq.on_turn_ended(&leader, "Plan ready.\n\nShould I split the API?")
        .await
        .unwrap();
    assert!(open_asks(&h, &root).is_empty(), "the leader is told first");
    lq.on_turn_ended(&leader, "I am waiting.").await.unwrap();
    let asks = open_asks(&h, &root);
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0].author, format!("run:{leader}"));
    assert!(asks[0].body.starts_with("The leader of \"root\""));
    lq.on_turn_ended(&leader, "Still: should I split it?")
        .await
        .unwrap();
    assert_eq!(open_asks(&h, &root).len(), 1, "its own open ask is enough");
}

#[path = "lessons_tests.rs"]
mod lessons;

#[path = "reopened_tests.rs"]
mod reopened;

#[path = "quiet_news_tests.rs"]
mod quiet_news;
