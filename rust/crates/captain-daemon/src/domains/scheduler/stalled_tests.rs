use std::collections::HashMap;

use captain_core::{AskKind, RunRole, TaskIntent};
use serde_json::json;

use super::super::next_step::{NEVER_STARTED, Wait};
use super::*;
use crate::domains::runs::service::STOPPED_BY_PERSON;
use crate::testkit::{Harness, live_run, set_intent, set_intent_as};

struct Case {
    h: Harness,
    startable: Vec<String>,
    room: bool,
    preparing: Option<String>,
    checking: bool,
}

impl Case {
    async fn new() -> Self {
        Self {
            h: Harness::new(true).await,
            startable: vec![],
            room: true,
            preparing: None,
            checking: false,
        }
    }

    async fn task(&self, parent: Option<&str>, phase: &str) -> String {
        let mut p = json!({"title": "T", "brief": "b", "acceptance": "a", "phase": phase});
        if let Some(parent) = parent {
            p["parentId"] = json!(parent);
        }
        let v = self.h.ok("task.create", p).await;
        v["task"]["id"].as_str().unwrap().to_owned()
    }

    fn run(&self, task: &str, role: RunRole, states: &[&str]) -> String {
        let id = live_run(&self.h.store, Some(task), role).id;
        for to in states {
            self.moved(&id, to, None);
        }
        id
    }

    fn moved(&self, run: &str, to: &str, signal: Option<&str>) {
        self.h.rt.clock.advance(1000);
        let p = serde_json::from_value(
            json!({"id": run, "to": to, "confidence": "certain", "signal": signal}),
        )
        .unwrap();
        self.h
            .store
            .command_as("system", |c, ctx| c.run_transition(ctx, &p))
            .unwrap();
    }

    fn intent(&self, task: &str, to: TaskIntent) {
        self.h.rt.clock.advance(1000);
        set_intent(&self.h.store, task, to);
    }

    fn card(&self, task: &str, route: &str) {
        let p = captain_core::CreateAskParams {
            body: "Which one?".into(),
            task_id: Some(task.to_owned()),
            kind: Some(AskKind::Question),
            route_to: Some(route.into()),
            ..Default::default()
        };
        self.h
            .store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
            .unwrap();
    }

    fn outside<T>(&self, read: impl FnOnce(&Outside<'_>) -> T) -> T {
        read(&Outside {
            startable: self.startable.iter().cloned().collect(),
            room: self.room,
            preparing: &|id| self.preparing.as_deref() == Some(id),
            checking: &|_| self.checking,
            background: &|_| false,
            auto_verify: true,
        })
    }

    fn all(&self) -> Vec<Still> {
        self.outside(|out| self.h.store.query(|c| still(c, out)))
            .unwrap()
    }

    /// The next step of every task.
    fn next(&self) -> HashMap<String, Next> {
        let read = |c: &Core, out: &Outside<'_>| {
            let look = Look::new(c, out)?;
            let of = |n: &captain_core::TaskNode| Ok((String::clone(&n.task.id), look.next(n)?));
            look.nodes.values().map(of).collect()
        };
        self.outside(|out| self.h.store.query(|c| read(c, out)))
            .unwrap()
    }

    /// Which tasks stand still, and why.
    fn found(&self) -> Vec<(String, Why)> {
        self.all().into_iter().map(|s| (s.task, s.why)).collect()
    }
}

#[tokio::test]
async fn a_worker_that_ended_by_itself_leaves_its_task_standing() {
    let c = Case::new().await;
    let t = c.task(None, "approved").await;
    assert_eq!(
        c.found(),
        vec![],
        "nobody started it: the person's to start"
    );
    let run = c.run(&t, RunRole::Worker, &["working"]);
    assert_eq!(c.found(), vec![]);
    c.moved(&run, "exited", None);
    assert_eq!(c.found(), vec![(t.clone(), Why::Ended(run.clone()))]);
    c.card(&t, "user");
    assert_eq!(c.found(), vec![], "the person has been told");
}

/// Its program was not there when it was to go on: read as a stop, the task stood still for good
/// with nobody told (exploratory 12/25).
#[tokio::test]
async fn a_worker_that_could_not_be_started_again_leaves_its_task_standing() {
    let c = Case::new().await;
    let t = c.task(None, "approved").await;
    let run = c.run(&t, RunRole::Worker, &["working", "exited"]);
    let again = |signal: &str| {
        let p = serde_json::from_value(json!({
            "taskId": t, "role": "worker", "adapter": "fake", "model": "haiku", "cwd": "/tmp",
            "runToken": format!("tok-{signal:0>32}"), "logPath": "/tmp/x.log", "resumedFrom": run,
        }))
        .unwrap();
        let next =
            c.h.store
                .command_as("system", |x, ctx| x.run_create(ctx, &p));
        let next = next.unwrap().run.run.id;
        assert_eq!(c.found(), vec![], "it is being started");
        c.moved(&next, "killed", Some(signal));
    };
    again("spawn_failed");
    assert_eq!(c.found(), vec![(t.clone(), Why::Ended(run.clone()))]);
    again("user:stop");
    assert_eq!(c.found(), vec![], "someone stopped it");
}

#[tokio::test]
async fn a_task_whose_agent_is_being_started_is_not_a_stall() {
    let mut c = Case::new().await;
    let root = c.task(None, "approved").await;
    let t = c.task(Some(&root), "approved").await;
    c.startable = vec![t.clone()];
    assert_eq!(c.found(), vec![(t.clone(), Why::NotStarted)]);
    c.preparing = Some(t);
    assert_eq!(c.found(), vec![]);
    c.preparing = Some(root);
    assert_eq!(c.found(), vec![], "its leader is started first");
}

#[tokio::test]
async fn a_worker_someone_stopped_is_not_a_stall() {
    let c = Case::new().await;
    let t = c.task(None, "approved").await;
    let run = c.run(&t, RunRole::Worker, &["working"]);
    c.moved(&run, "killed", None);
    assert_eq!(c.found(), vec![]);
}

#[tokio::test]
async fn a_start_lost_in_a_restart_is_a_stall() {
    let c = Case::new().await;
    let t = c.task(None, "approved").await;
    let run = c.run(&t, RunRole::Worker, &[]);
    c.moved(&run, "killed", Some(NEVER_STARTED));
    assert_eq!(c.found(), vec![(t, Why::NotStarted)]);
}

#[tokio::test]
async fn a_status_the_person_set_after_the_run_is_theirs() {
    let c = Case::new().await;
    let t = c.task(None, "approved").await;
    c.run(&t, RunRole::Worker, &["working", "exited"]);
    c.intent(&t, TaskIntent::Blocked);
    assert_eq!(c.found(), vec![]);
    c.intent(&t, TaskIntent::Todo);
    assert_eq!(c.found(), vec![]);
}

#[tokio::test]
async fn a_check_that_is_not_running_is_a_stall() {
    let mut c = Case::new().await;
    let t = c.task(None, "approved").await;
    c.intent(&t, TaskIntent::Verify);
    let all = c.all();
    assert_eq!(all[0].why, Why::NotChecked);
    assert!(all[0].slow, "the person may be checking it themselves");
    c.checking = true;
    assert_eq!(c.found(), vec![]);
}

#[tokio::test]
async fn a_lost_check_shows_though_the_person_has_the_worker() {
    let c = Case::new().await;
    let t = c.task(None, "approved").await;
    let run = c.run(&t, RunRole::Worker, &["working"]);
    let taken = serde_json::from_value(json!({"id": run, "takenOver": true})).unwrap();
    c.h.store
        .command_as("user", |c, ctx| c.run_update(ctx, &taken))
        .unwrap();
    assert_eq!(c.found(), vec![], "they work on it together");
    c.h.rt.clock.advance(1000);
    set_intent_as(&c.h.store, "system", &t, TaskIntent::Verify);
    assert_eq!(c.found(), vec![], "its turn is not over");
    c.moved(&run, "idle", None);
    assert_eq!(c.found(), vec![(t, Why::NotChecked)]);
}

#[tokio::test]
async fn a_ready_subtask_waits_for_room_but_not_for_nobody() {
    let mut c = Case::new().await;
    let root = c.task(None, "approved").await;
    let kid = c.task(Some(&root), "approved").await;
    c.startable = vec![kid.clone()];
    c.room = false;
    assert_eq!(c.found(), vec![]);
    c.room = true;
    assert_eq!(c.found(), vec![(kid, Why::NotStarted)]);
    c.intent(&root, TaskIntent::Blocked);
    assert_eq!(c.found(), vec![], "the tree is paused");
}

#[tokio::test]
async fn a_subtask_that_depends_on_another_waits() {
    let c = Case::new().await;
    let root = c.task(None, "approved").await;
    let first = c.task(Some(&root), "approved").await;
    let second = c.task(Some(&root), "approved").await;
    c.h.ok(
        "task.addDep",
        json!({"blockerId": first, "blockedId": second}),
    )
    .await;
    c.run(&first, RunRole::Worker, &["working"]);
    assert_eq!(c.found(), vec![]);
}

#[tokio::test]
async fn a_tree_whose_subtasks_are_finished_must_go_on() {
    let c = Case::new().await;
    let root = c.task(None, "approved").await;
    let kid = c.task(Some(&root), "approved").await;
    c.intent(&kid, TaskIntent::Done);
    assert_eq!(c.found(), vec![(root.clone(), Why::NotHandedOver)]);
    let leader = c.run(&root, RunRole::Leader, &["working"]);
    assert_eq!(c.found(), vec![], "its leader is at work");
    c.moved(&leader, "idle", None);
    let p = serde_json::from_value(json!({
        "taskId": root, "stage": "verifier", "result": "fail", "passed": 0, "total": 1, "summary": "does not\nbuild"
    }))
    .unwrap();
    let fails = || {
        c.h.rt.clock.advance(1000);
        c.h.store
            .command_as("system", |x, ctx| x.verdict_record(ctx, &p))
            .unwrap();
    };
    fails();
    let why = Why::NotPassed {
        leader: Some(leader),
        said: "does not build".into(),
    };
    assert_eq!(c.found(), vec![(root.clone(), why.clone())]);
    // A worker mends it in a subtask that still counts as finished (real use, 12/25).
    let worker = c.run(&kid, RunRole::Worker, &["working"]);
    assert_eq!(c.found(), vec![], "somebody is on it");
    c.moved(&worker, "exited", None);
    assert_eq!(c.found(), vec![(root.clone(), why)]);
    // "Verify again" closed the card; the check failed once more and nobody heard (P63a, 12/23).
    let before = c.all()[0].moved.clone();
    fails();
    assert!(c.all()[0].moved > before);
    c.intent(&kid, TaskIntent::Todo);
    c.intent(&kid, TaskIntent::Done);
    assert_eq!(
        c.found(),
        vec![(root, Why::NotHandedOver)],
        "something was done since"
    );
}

#[tokio::test]
async fn an_idle_subtask_worker_counts_once_the_whole_tree_is_quiet() {
    let c = Case::new().await;
    let root = c.task(None, "approved").await;
    let a = c.task(Some(&root), "approved").await;
    let b = c.task(Some(&root), "approved").await;
    let idle = c.run(&a, RunRole::Worker, &["working", "idle"]);
    let other = c.run(&b, RunRole::Worker, &["working"]);
    assert_eq!(c.found(), vec![]);
    c.moved(&other, "idle", None);
    let all = c.all();
    assert_eq!(all.len(), 2);
    assert!(all.iter().all(|s| s.slow && s.root == root));
    assert_eq!(all[0].why, Why::Quiet(idle));
}

#[tokio::test]
async fn a_subtask_its_agent_set_blocked_counts_once_the_tree_is_quiet() {
    let c = Case::new().await;
    let root = c.task(None, "approved").await;
    let leader = c.run(&root, RunRole::Leader, &["working"]);
    let kid = c.task(Some(&root), "approved").await;
    let run = c.run(&kid, RunRole::Worker, &["working", "idle"]);
    let set = |who: &str, to: &str| {
        c.h.rt.clock.advance(1000);
        let t = c.h.store.query(|x| x.task_get(&kid)).unwrap().task.task;
        let p = serde_json::from_value(
            json!({"id": kid, "expectVersion": t.version, "patch": {"intent": to}}),
        )
        .unwrap();
        c.h.store
            .command_as(who, |x, ctx| x.task_update(ctx, &p))
            .unwrap();
    };
    set(&format!("run:{run}"), "blocked");
    assert_eq!(c.found(), vec![], "its leader is at it");
    c.moved(&leader, "idle", None);
    assert_eq!(c.found(), vec![(kid.clone(), Why::Blocked(run.clone()))]);
    assert!(c.all()[0].slow);
    c.moved(&run, "exited", None);
    assert_eq!(c.found(), vec![(kid.clone(), Why::Ended(run))]);
    let by_leader = c.run(&kid, RunRole::Worker, &["working", "idle"]);
    c.moved(&by_leader, "killed", Some("process:exit"));
    assert_eq!(
        c.found(),
        vec![(kid.clone(), Why::Ended(by_leader))],
        "its leader stopped it and left it at that"
    );
    let stopped = c.run(&kid, RunRole::Worker, &["working", "idle"]);
    c.moved(&stopped, "killed", Some(STOPPED_BY_PERSON));
    assert_eq!(c.found(), vec![], "{stopped}: the person stopped it");
    c.moved(&leader, "exited", None);
    let id = serde_json::from_value(json!({"id": root})).unwrap();
    let store = &c.h.store;
    store
        .command_as("user", |x, ctx| x.task_archive(ctx, &id))
        .unwrap();
    store
        .command_as("user", |x, ctx| x.task_unarchive(ctx, &id))
        .unwrap();
    assert_eq!(
        c.found(),
        vec![(kid.clone(), Why::Ended(stopped))],
        "it was stopped to archive the tree, which is back"
    );
    set("user", "todo");
    set("user", "blocked");
    assert_eq!(c.found(), vec![], "the person paused it");
}

// Exploratory test 12/25: a new subtask under it waited for good, and nobody was told.
#[tokio::test]
async fn a_subtask_an_agent_set_blocked_holds_up_what_is_added_under_it() {
    let c = Case::new().await;
    let root = c.task(None, "approved").await;
    let leader = c.run(&root, RunRole::Leader, &["working", "idle"]);
    let part = c.task(Some(&root), "approved").await;
    let run = c.run(&part, RunRole::Worker, &["working", "idle"]);
    let blocked = |who: &str| {
        c.intent(&part, TaskIntent::Todo);
        c.h.rt.clock.advance(1000);
        set_intent_as(&c.h.store, who, &part, TaskIntent::Blocked);
    };
    blocked(&format!("run:{run}"));
    let kid = c.task(Some(&part), "approved").await;
    assert_eq!(c.next()[&kid], Next::Wait(Wait::Above));
    assert_eq!(c.found(), vec![(part.clone(), Why::HeldUp)]);
    assert!(c.all()[0].slow);
    blocked(&format!("run:{leader}"));
    assert_eq!(c.found(), vec![(part.clone(), Why::HeldUp)]);
    blocked("user");
    assert_eq!(c.found(), vec![], "the person paused it");
    blocked("captain");
    assert_eq!(c.found(), vec![], "Quoll paused it for the person");
}

// Exploratory test 12/25: thousands of random trees, looked at for one nobody told the person about.
#[tokio::test]
async fn what_a_leader_set_blocked_before_anyone_worked_on_it_counts() {
    let c = Case::new().await;
    let root = c.task(None, "approved").await;
    let leader = c.run(&root, RunRole::Leader, &["working", "idle"]);
    let part = c.task(Some(&root), "approved").await;
    let set = |task: &str, to| {
        c.h.rt.clock.advance(1000);
        set_intent_as(&c.h.store, &format!("run:{leader}"), task, to);
    };
    set(&part, TaskIntent::Blocked);
    assert_eq!(c.found(), vec![(part.clone(), Why::HeldUp)]);
    set(&part, TaskIntent::Todo);
    set(&root, TaskIntent::Blocked);
    assert_eq!(
        c.found(),
        vec![(root.clone(), Why::HeldUp)],
        "the main task"
    );
}

#[tokio::test]
async fn drafts_and_cards_for_the_leader() {
    let c = Case::new().await;
    c.task(None, "draft").await;
    assert_eq!(c.found(), vec![]);
    let root = c.task(None, "approved").await;
    let kid = c.task(Some(&root), "approved").await;
    let run = c.run(&kid, RunRole::Worker, &["working", "exited"]);
    // The person does not see a card for the leader.
    c.card(&kid, "captain");
    assert_eq!(c.found(), vec![(kid, Why::Ended(run))]);
}

fn trial_of(c: &Case, task: &str) -> String {
    use captain_core::domains::trials::{CreateTrialParams, NewTrialVariant};
    let p = CreateTrialParams {
        task_id: task.to_owned(),
        brief_snapshot: "b".into(),
        brief_hash: "h".into(),
        base_sha: "0".repeat(40),
        budget_usd: 1.0,
        verifier_model: "haiku".into(),
        variants: vec![1, 2]
            .into_iter()
            .map(|k| NewTrialVariant {
                model: "haiku".into(),
                effort: None,
                branch: format!("trial/{k}"),
                worktree_path: format!("/tmp/trial-{k}"),
            })
            .collect(),
        id: None,
    };
    let created =
        c.h.store
            .command_as("user", |c, ctx| c.trial_create(ctx, &p));
    created.unwrap().trial.trial.id
}

/// It had asked its leader, which did nothing with it: the eval ran for good.
#[tokio::test]
async fn an_agent_of_an_eval_that_nobody_answers_is_a_stall() {
    let c = Case::new().await;
    let t = c.task(None, "approved").await;
    let trial_id = trial_of(&c, &t);
    let runs = [1, 2].map(|variant| {
        let run_id = c.run(&t, RunRole::Worker, &["working"]);
        let p = captain_core::domains::trials::VariantRunParams {
            trial_id: trial_id.clone(),
            variant,
            run_id: run_id.clone(),
        };
        c.h.store
            .command_as("system", |c, ctx| c.trial_variant_set_run(ctx, &p))
            .unwrap();
        run_id
    });
    c.moved(&runs[0], "idle", None);
    assert_eq!(c.found(), vec![], "the other one works");
    c.moved(&runs[1], "exited", None);
    assert_eq!(c.found(), vec![(t.clone(), Why::Quiet(runs[0].clone()))]);
    c.card(&t, "user");
    assert_eq!(c.found(), vec![], "the person is asked");
}

#[tokio::test]
async fn a_picked_trial_that_did_not_finish_its_task_is_a_stall() {
    use captain_core::domains::trials::{PickParams, VariantEndParams, VariantRunParams};
    let c = Case::new().await;
    let t = c.task(None, "approved").await;
    let trial_id = trial_of(&c, &t);
    let store = &c.h.store;
    let elsewhere = c.task(None, "approved").await;
    for variant in [1, 2] {
        let p = VariantRunParams {
            trial_id: trial_id.clone(),
            variant,
            run_id: c.run(&elsewhere, RunRole::Worker, &["working"]),
        };
        store
            .command_as("system", |c, ctx| c.trial_variant_set_run(ctx, &p))
            .unwrap();
        let p = VariantEndParams {
            trial_id: trial_id.clone(),
            variant,
            outcome: Some(captain_core::TrialOutcome::Finished),
            ..VariantEndParams::default()
        };
        store
            .command_as("system", |c, ctx| c.trial_variant_end(ctx, &p))
            .unwrap();
    }
    assert_eq!(c.found(), vec![], "the person has a version to pick");
    let p = PickParams {
        trial_id,
        variant: 1,
        reason: "better".into(),
    };
    store
        .command_as("user", |c, ctx| c.trial_pick(ctx, &p))
        .unwrap();
    assert_eq!(c.found(), vec![(t.clone(), Why::NotAdopted)]);
    c.intent(&t, TaskIntent::Done);
    c.intent(&t, TaskIntent::Todo);
    assert_eq!(c.found(), vec![], "the person reopened it");
}

#[tokio::test]
async fn drafts_left_alone_under_an_approved_task_hold_it_open() {
    let mut c = Case::new().await;
    let root = c.task(None, "approved").await;
    let done = c.task(Some(&root), "approved").await;
    c.task(Some(&root), "draft").await;
    let run = c.run(&done, RunRole::Worker, &["working"]);
    assert_eq!(c.found(), vec![], "other work still runs");
    c.moved(&run, "exited", None);
    c.intent(&done, TaskIntent::Done);
    let left = Why::OnlyDrafts(vec!["T".into()]);
    assert_eq!(c.found(), vec![(root.clone(), left)]);
    assert!(c.all()[0].slow, "the person may still be writing it");
    let ready = c.task(Some(&root), "approved").await;
    c.startable = vec![ready];
    c.room = false;
    assert_eq!(c.found(), vec![], "a subtask still has its turn to come");
}

/// Its leader was to write the plan and ended: no review, no card (exploratory test 12/23).
#[tokio::test]
async fn a_draft_whose_leader_ended_before_the_plan_stands_still() {
    let c = Case::new().await;
    let t = c.task(None, "draft").await;
    assert_eq!(c.found(), vec![], "a draft nobody plans is the person's");
    let run = c.run(&t, RunRole::Leader, &["working"]);
    assert_eq!(c.found(), vec![]);
    c.moved(&run, "exited", None);
    assert_eq!(c.found(), vec![(t.clone(), Why::NotPlanned(run))]);
    c.h.rt.clock.advance(1000);
    c.h.ok("plan.submit", json!({"id": t})).await;
    assert_eq!(c.found(), vec![], "the person is asked");
    let asks =
        c.h.ok("ask.list", json!({"taskId": t, "state": "open"}))
            .await;
    c.h.ok("ask.dismiss", json!({"id": asks["items"][0]["id"]}))
        .await;
    assert_eq!(c.found(), vec![], "the person closed it");
}

#[tokio::test]
async fn a_draft_whose_leader_was_stopped_is_left_alone() {
    let c = Case::new().await;
    let t = c.task(None, "draft").await;
    c.run(&t, RunRole::Leader, &["working", "killed"]);
    assert_eq!(c.found(), vec![]);
}

#[tokio::test]
async fn every_task_has_a_next_step_or_says_what_it_waits_for() {
    let mut c = Case::new().await;
    let root = c.task(None, "approved").await;
    let first = c.task(Some(&root), "approved").await;
    let second = c.task(Some(&root), "approved").await;
    let deps = json!({"blockerId": first, "blockedId": second});
    c.h.ok("task.addDep", deps).await;
    let draft = c.task(None, "draft").await;
    let is = |c: &Case, want: [(&String, Next); 3]| {
        let now = c.next();
        for (task, step) in want {
            assert_eq!(now[task], step);
        }
    };
    let wait = Next::Wait;
    c.startable = vec![first.clone()];
    is(
        &c,
        [
            (&root, wait(Wait::Subtasks)),
            (&first, Next::StartWorker),
            (&second, wait(Wait::Tasks)),
        ],
    );
    assert_eq!(c.next()[&draft], wait(Wait::Person));
    c.room = false;
    assert_eq!(c.next()[&first], wait(Wait::Room));
    c.preparing = Some(first.clone());
    assert_eq!(c.next()[&first], wait(Wait::Start));
    c.preparing = None;
    c.startable.clear();
    c.run(&first, RunRole::Worker, &["working"]);
    assert_eq!(c.next()[&first], wait(Wait::Agent));
    c.intent(&root, TaskIntent::Blocked);
    is(
        &c,
        [
            (&root, wait(Wait::Person)),
            (&first, wait(Wait::Above)),
            (&second, wait(Wait::Above)),
        ],
    );
    c.intent(&root, TaskIntent::Todo);
    c.intent(&first, TaskIntent::Done);
    c.card(&second, "user");
    is(
        &c,
        [
            (&root, wait(Wait::Subtasks)),
            (&first, Next::Settled),
            (&second, wait(Wait::Answer)),
        ],
    );
}

#[tokio::test]
async fn finished_subtasks_lead_to_the_check() {
    let c = Case::new().await;
    let root = c.task(None, "approved").await;
    let kid = c.task(Some(&root), "approved").await;
    c.intent(&kid, TaskIntent::Done);
    assert_eq!(c.next()[&root], Next::HandOver);
    c.intent(&root, TaskIntent::Verify);
    let by_person = true;
    assert_eq!(c.next()[&root], Next::Check { by_person });
    c.intent(&root, TaskIntent::Done);
    assert_eq!(c.next()[&root], Next::Settled);
}

#[tokio::test]
async fn an_agent_at_work_above_or_ending_its_turn_holds_up_no_step() {
    let mut c = Case::new().await;
    let root = c.task(None, "approved").await;
    let kid = c.task(Some(&root), "approved").await;
    c.startable = vec![kid.clone()];
    c.run(&root, RunRole::Leader, &["working"]);
    assert_eq!(c.next()[&kid], Next::StartWorker);
    c.startable.clear();
    let worker = c.run(&kid, RunRole::Worker, &["working"]);
    c.intent(&kid, TaskIntent::Verify);
    let by_person = true;
    assert_eq!(c.next()[&kid], Next::Check { by_person });
    assert_eq!(c.found(), vec![], "but no card while somebody works");
    c.moved(&worker, "exited", None);
    c.run(&kid, RunRole::Verifier, &["working"]);
    assert_eq!(c.next()[&kid], Next::Wait(Wait::Agent));
}

#[tokio::test]
async fn new_work_under_a_reopened_tree_leads_to_its_check() {
    let c = Case::new().await;
    let root = c.task(None, "approved").await;
    let first = c.task(Some(&root), "approved").await;
    c.intent(&first, TaskIntent::Done);
    c.intent(&root, TaskIntent::Done);
    c.intent(&root, TaskIntent::Todo);
    assert_eq!(c.found(), vec![], "the person says next what is missing");
    let second = c.task(Some(&root), "approved").await;
    c.intent(&second, TaskIntent::Done);
    assert_eq!(c.next()[&root], Next::HandOver);
    assert_eq!(c.found(), vec![(root, Why::NotHandedOver)]);
}

#[tokio::test]
async fn a_draft_that_was_worked_on_is_checked() {
    let c = Case::new().await;
    let draft = c.task(None, "draft").await;
    assert_eq!(c.next()[&draft], Next::Wait(Wait::Person));
    c.intent(&draft, TaskIntent::Verify);
    let by_person = true;
    assert_eq!(c.next()[&draft], Next::Check { by_person });
}
