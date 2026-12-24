#![allow(clippy::many_single_char_names)]
use super::*;
use crate::caller::{Caller, CallerRun};
use crate::domain::CallOptions;
use crate::run_control::StartRunRequest;
use crate::testkit::{Harness, RunCall, settle};
use captain_core::{Run, RunRole, RunState, TaskIntent};
use serde_json::json;

pub(super) async fn task(h: &Harness) -> String {
    h.ok(
        "task.create",
        json!({"title": "t", "brief": "do it", "acceptance": "1. it works"}),
    )
    .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned()
}

pub(super) fn config(h: &Harness, cfg: &serde_json::Value) {
    std::fs::create_dir_all(&h.rt.config.home).unwrap();
    std::fs::write(h.rt.config.home.join("config.json"), cfg.to_string()).unwrap();
}

pub(super) fn started(h: &Harness) -> Vec<StartRunRequest> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Start(r) => Some(r),
            _ => None,
        })
        .collect()
}

fn verifier(run_id: &str, task: &str) -> Caller {
    Caller {
        token: None,
        actor: format!("run:{run_id}"),
        kind: captain_protocol::Role::Verifier,
        run: Some(CallerRun {
            id: run_id.to_owned(),
            role: captain_protocol::Role::Verifier,
            task_id: Some(task.to_owned()),
            trial_id: None,
        }),
    }
}

async fn ended(h: &Harness, run_id: &str) {
    let run = h.store.query(|c| c.run_get(run_id)).unwrap().run;
    h.rt.bus.emit(&RunChanged(Run {
        state: RunState::Idle,
        ..run
    }));
    settle().await;
}

pub(super) async fn record(h: &Harness, run_id: &str, task: &str, v: serde_json::Value) {
    h.call_as(
        &verifier(run_id, task),
        "verdict.record",
        v,
        CallOptions::default(),
    )
    .await
    .unwrap();
    settle().await;
}

/// Spawned work here runs git: give it real time, not just yields.
/// Half a minute at most: on a busy machine five seconds were too few. What never comes is no wait:
/// a test that let the time run out took all of it.
#[track_caller]
pub(super) fn until(mut cond: impl FnMut() -> bool) -> impl Future<Output = ()> {
    let from = std::panic::Location::caller();
    async move {
        for _ in 0..1500 {
            if cond() {
                return;
            }
            settle().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        panic!("it never came: {from}");
    }
}

pub(super) fn intent(h: &Harness, id: &str) -> TaskIntent {
    h.store.query(|c| c.task_get(id)).unwrap().task.task.intent
}

pub(super) fn asks(h: &Harness, id: &str) -> Vec<captain_core::Ask> {
    h.store
        .query(|c| {
            c.ask_list(&AskListParams {
                task_id: Some(id.to_owned()),
                ..AskListParams::default()
            })
        })
        .unwrap()
        .items
}

#[tokio::test]
async fn a_failing_command_fails_without_a_verifier() {
    let h = Harness::new(true).await;
    config(
        &h,
        &json!({"verify": {"commands": ["true", "echo nope; exit 3"]}}),
    );
    let id = task(&h).await;
    let out = h.ok("task.verify", json!({"id": id})).await;
    assert_eq!(out["verdict"]["result"], "fail");
    assert_eq!(out["verdict"]["stage"], "commands");
    let summary = out["verdict"]["summary"].as_str().unwrap();
    assert!(
        summary.starts_with("`echo nope; exit 3` failed:\nnope"),
        "{summary}"
    );
    assert!(started(&h).is_empty());
    let a = asks(&h, &id);
    assert_eq!(a[0].kind, AskKind::VerifyFail);
    assert_eq!(a[0].route_to, "user");
    // A new verification supersedes the last failure.
    h.ok("task.verify", json!({"id": id})).await;
    let a = asks(&h, &id);
    assert_eq!(a.iter().filter(|a| a.state == AskState::Open).count(), 1);
    assert!(a.iter().any(|a| a.state == AskState::Dismissed));
}

#[tokio::test]
async fn the_commands_show_while_they_run_and_beside_the_verifier_after() {
    let h = Harness::new(true).await;
    let go = h.rt.config.home.join("go");
    let wait = format!(
        "echo building; until [ -f {} ]; do sleep 0.05; done",
        go.display()
    );
    config(
        &h,
        &json!({"verify": {"commands": ["echo linted", wait, "echo tested"]}}),
    );
    let id = task(&h).await;
    let look = async |p: serde_json::Value| h.ok("verdict.checks", p).await["commands"].clone();
    let part = |list: &serde_json::Value, key: &str| -> Vec<serde_json::Value> {
        let all = list.as_array().unwrap();
        all.iter().map(|c| c[key].clone()).collect()
    };
    assert_eq!(look(json!({"taskId": id})).await, json!([]));

    let watch = async {
        loop {
            let now = look(json!({"taskId": id})).await;
            if now[1]["output"] == "building" {
                assert_eq!(part(&now, "state"), ["passed", "running", "waiting"]);
                assert_eq!(now[0]["output"], "linted");
                assert!(now[1]["startedAt"].is_string() && now[1]["endedAt"].is_null());
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        std::fs::write(&go, "").unwrap();
    };
    let (out, ()) = tokio::join!(h.ok("task.verify", json!({"id": id})), watch);

    assert_eq!(look(json!({"taskId": id})).await, json!([]), "over");
    let run = out["verifierRunId"].as_str().unwrap();
    let after = look(json!({"taskId": id, "runId": run})).await;
    assert_eq!(part(&after, "state"), ["passed", "passed", "passed"]);
    assert_eq!(part(&after, "output"), ["linted", "building", "tested"]);
    let other = task(&h).await;
    let e = h
        .user("verdict.checks", json!({"taskId": other, "runId": run}))
        .await;
    assert!(e.is_err());
}

#[tokio::test]
async fn a_pass_finishes_the_task_and_a_verdict_counts_once() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let worker = h.agent(RunRole::Worker, Some(&id));
    let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
    h.call_as(
        &worker,
        "task.update",
        json!({"id": id, "expectVersion": v, "patch": {"intent": "verify"}}),
        CallOptions::default(),
    )
    .await
    .unwrap();
    let w = h.domains.worktrees.ensure(&id).await.unwrap();
    std::fs::write(std::path::Path::new(&w.path).join("wip.txt"), "x").unwrap();
    let out = h.ok("task.verify", json!({"id": id})).await;
    let run = out["verifierRunId"].as_str().unwrap().to_owned();
    let req = &started(&h)[0];
    assert_eq!(req.role, RunRole::Verifier);
    // Captain merges commits only, and the verifier reads the directory.
    assert!(req.brief.contains("## Not committed"), "{}", req.brief);
    assert!(req.brief.contains("- wip.txt\n"), "{}", req.brief);
    assert!(req.brief.contains("## The task as the worker got it"));
    assert!(
        req.brief
            .contains("- No verify commands are configured for this repository.")
    );
    let busy = h.user("task.verify", json!({"id": id})).await.unwrap_err();
    assert_eq!(busy.code, ErrorCode::Conflict);
    record(
        &h,
        &run,
        &id,
        json!({"result": "pass", "passed": 1, "total": 1, "summary": "all 1 criteria hold"}),
    )
    .await;
    until(|| intent(&h, &id) == TaskIntent::Done).await;
    assert_eq!(intent(&h, &id), TaskIntent::Done);
    assert!(h.runs.calls().contains(&RunCall::Stop(run.clone())));
    let again = h
        .call_as(
            &verifier(&run, &id),
            "verdict.record",
            json!({"result": "fail", "summary": "x"}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(again.code, ErrorCode::Conflict);
}

#[tokio::test]
async fn a_fail_reopens_the_task_and_tells_the_worker() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let worker = h.agent(RunRole::Worker, Some(&id)).run.unwrap().id;
    let out = h.ok("task.verify", json!({"id": id})).await;
    let run = out["verifierRunId"].as_str().unwrap().to_owned();
    record(
        &h,
        &run,
        &id,
        json!({"result": "partial", "passed": 0, "total": 1, "summary": "it does not work"}),
    )
    .await;
    until(|| {
        !asks(&h, &id).is_empty()
            && intent(&h, &id) == TaskIntent::Todo
            && h.runs
                .calls()
                .iter()
                .any(|c| matches!(c, RunCall::Send(..)))
    })
    .await;
    let a = asks(&h, &id);
    assert_eq!(a[0].kind, AskKind::VerifyFail);
    assert_eq!(
        a[0].body,
        "Verification of \"t\" partial (0/1):\nit does not work"
    );
    assert!(h.runs.calls().iter().any(|c| matches!(c, RunCall::Send(to, text) if *to == worker && text.ends_with("Fix this, then set the task to verify again."))));
    assert_eq!(intent(&h, &id), TaskIntent::Todo);
}

/// Exploratory Y16 12/22: the verifier added a sentence of the brief to the criteria.
/// The desktop's 「交给验收」 on the card of a worker that set its task blocked.
#[tokio::test]
async fn a_blocked_task_the_person_has_checked_goes_on_from_the_verdict() {
    for (verdict, then) in [("pass", TaskIntent::Done), ("fail", TaskIntent::Todo)] {
        let h = Harness::new(true).await;
        let id = task(&h).await;
        let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
        h.ok(
            "task.update",
            json!({"id": id, "expectVersion": v, "patch": {"intent": "blocked"}}),
        )
        .await;
        let out = h.ok("task.verify", json!({"id": id})).await;
        let run = out["verifierRunId"].as_str().unwrap().to_owned();
        let n = i64::from(verdict == "pass");
        record(
            &h,
            &run,
            &id,
            json!({"result": verdict, "passed": n, "total": 1, "summary": "looked"}),
        )
        .await;
        until(|| intent(&h, &id) != TaskIntent::Blocked).await;
        assert_eq!(intent(&h, &id), then, "{verdict}");
    }
}

#[tokio::test]
async fn a_verdict_on_more_criteria_than_the_task_lists_is_refused_and_can_be_corrected() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let out = h.ok("task.verify", json!({"id": id})).await;
    let run = out["verifierRunId"].as_str().unwrap().to_owned();
    let added = json!({"result": "partial", "passed": 1, "total": 2, "summary": "- [pass] works\n- [unchecked] in order"});
    let err = h
        .call_as(
            &verifier(&run, &id),
            "verdict.record",
            added,
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(err.code, ErrorCode::Validation);
    assert!(err.message.contains("1. it works"), "{}", err.message);
    assert!(asks(&h, &id).is_empty());
    let v = json!({"result": "pass", "passed": 1, "total": 1, "summary": "all 1 criteria hold"});
    record(&h, &run, &id, v).await;
    until(|| intent(&h, &id) == TaskIntent::Done).await;
    assert_eq!(intent(&h, &id), TaskIntent::Done);
}

fn told(h: &Harness, needle: &str) -> bool {
    h.runs
        .calls()
        .iter()
        .any(|c| matches!(c, RunCall::Send(_, text) if text.contains(needle)))
}

/// A check of `id` ended with a partial verdict; its open ask.
async fn partial(h: &Harness, id: &str, summary: &str) -> captain_core::Ask {
    let out = h.ok("task.verify", json!({"id": id})).await;
    let run = out["verifierRunId"].as_str().unwrap().to_owned();
    let v = json!({"result": "partial", "passed": 0, "total": 1, "summary": summary});
    record(h, &run, id, v).await;
    let open = || {
        asks(h, id)
            .into_iter()
            .find(|a| a.state == AskState::Open && a.kind == AskKind::VerifyFail)
    };
    until(|| open().is_some() && intent(h, id) == TaskIntent::Todo).await;
    open().unwrap()
}

#[tokio::test]
async fn a_worker_is_not_told_to_fix_what_only_could_not_be_checked() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    h.agent(RunRole::Worker, Some(&id));
    let ask = partial(
        &h,
        &id,
        "The page could not be opened.\n- [unchecked] it works: no network",
    )
    .await;
    assert_eq!(ask.route_to, "user");
    settle().await;
    assert!(!told(&h, "Fix this"));
}

/// Mac mini 12/22: a worker that could not fix it handed over again at once, and each handover
/// replaced the person's card.
#[tokio::test]
async fn once_the_person_decides_the_worker_is_not_sent_round_again() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    h.agent(RunRole::Worker, Some(&id));
    let fixes = || {
        h.runs
            .calls()
            .iter()
            .filter(|c| matches!(c, RunCall::Send(_, text) if text.contains("Fix this")))
            .count()
    };
    for round in 1..=MAX_FAILED_CHECKS {
        let ask = partial(&h, &id, "lint fails").await;
        if round < MAX_FAILED_CHECKS {
            until(|| fixes() >= round).await;
        } else {
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        assert_eq!(fixes(), round.min(MAX_FAILED_CHECKS - 1));
        assert_eq!(
            ask.body.contains("this comes to you"),
            round == MAX_FAILED_CHECKS
        );
    }
}

/// Real Claude 12/23: a red card for the seconds its worker needed to mend it.
#[tokio::test]
async fn the_person_hears_of_a_failed_check_only_when_nobody_mends_it() {
    let flag = [("CAPTAIN_WORKER_HANDOVER", "1")];
    let failed = |h: &Harness, id: &str| {
        asks(h, id)
            .iter()
            .filter(|a| a.kind == AskKind::VerifyFail && a.state == AskState::Open)
            .count()
    };
    let h = Harness::with_vars(&flag).await;
    let id = task(&h).await;
    h.agent(RunRole::Worker, Some(&id));
    for round in 1..MAX_FAILED_CHECKS {
        let out = h.ok("task.verify", json!({"id": id})).await;
        let run = out["verifierRunId"].as_str().unwrap().to_owned();
        let v = json!({"result": "partial", "passed": 0, "total": 1, "summary": "lint fails"});
        record(&h, &run, &id, v).await;
        let fixes = || {
            let calls = h.runs.calls();
            let sent = |c: &&RunCall| matches!(c, RunCall::Send(_, t) if t.contains("Fix this"));
            calls.iter().filter(sent).count()
        };
        until(|| fixes() == round).await;
        assert_eq!(failed(&h, &id), 0, "round {round}");
    }
    let last = partial(&h, &id, "lint fails").await;
    assert!(last.body.contains("this comes to you"), "{}", last.body);

    // Nobody works on it.
    let h = Harness::with_vars(&flag).await;
    let id = task(&h).await;
    partial(&h, &id, "lint fails").await;

    // Nothing to mend.
    let h = Harness::with_vars(&flag).await;
    let id = task(&h).await;
    h.agent(RunRole::Worker, Some(&id));
    partial(&h, &id, "No page.\n- [unchecked] it works: no network").await;
}

/// #578: nothing but editing the criteria could finish a task whose check keeps failing for a
/// reason outside it.
#[tokio::test]
async fn the_person_can_accept_a_failed_check_and_a_leader_cannot() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    h.agent(RunRole::Worker, Some(&id));
    let ask = partial(&h, &id, "lint fails").await;
    assert_eq!(ask.options, [answers::ACCEPT]);
    h.ok("ask.answer", json!({"id": ask.id, "text": answers::ACCEPT}))
        .await;
    until(|| intent(&h, &id) == TaskIntent::Done).await;
    assert_eq!(intent(&h, &id), TaskIntent::Done);
    let v = h.store.query(|c| c.verdict_list(&id)).unwrap().remove(0);
    assert_eq!(v.result, VerdictResult::Pass);
    assert_eq!((v.passed, v.verifier_run_id), (Some(0), None));
    assert_eq!(
        v.summary,
        "Accepted as is by the person. The check had found:\nlint fails"
    );
    assert!(!told(&h, answers::ACCEPT), "the worker is not woken");

    // The same words from an agent are refused with what it can do instead: nothing changes.
    let root = task(&h).await;
    let p = json!({"title": "c", "brief": "b", "acceptance": "1. it works", "parentId": root});
    let other = h.ok("task.create", p).await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.agent(RunRole::Worker, Some(&other));
    let leader = h.agent(RunRole::Leader, Some(&root));
    let ask = partial(&h, &other, "lint fails").await;
    let answer = |text: &str| json!({"id": ask.id, "text": text});
    let opts = crate::domain::CallOptions::default;
    let e = h
        .call_as(&leader, "ask.answer", answer(answers::ACCEPT), opts())
        .await
        .unwrap_err();
    assert!(e.message.contains("only the person"), "{e:?}");
    assert!(e.hint.unwrap().contains("--kind evidence"));
    let state = |id: &str| asks(&h, id).into_iter().find(|a| a.id == ask.id);
    assert_eq!(state(&other).unwrap().state, AskState::Open);
    assert_eq!(intent(&h, &other), TaskIntent::Todo);
    h.call_as(&leader, "ask.answer", answer("shot.png is there"), opts())
        .await
        .unwrap();
    assert_eq!(state(&other).unwrap().state, AskState::Answered);
}

/// #578: the check ran again without the answer that settled it, and failed the same way.
#[tokio::test]
async fn an_answer_to_a_failed_check_reaches_the_next_check() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let ask = partial(&h, &id, "the old page still 404s").await;
    h.ok(
        "ask.answer",
        json!({"id": ask.id, "text": "that page is gone on purpose"}),
    )
    .await;
    h.ok("task.verify", json!({"id": id})).await;
    let brief = started(&h).pop().unwrap().brief;
    assert!(
        brief.contains("an earlier check reported: Verification of \"t\" partial (0/1): the old page still 404s The person answered: that page is gone on purpose"),
        "{brief}"
    );
}

#[tokio::test]
async fn a_silent_verifier_runs_once_more_then_comes_to_the_person() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let first = h.ok("task.verify", json!({"id": id})).await["verifierRunId"]
        .as_str()
        .unwrap()
        .to_owned();
    ended(&h, &first).await;
    until(|| started(&h).len() == 2).await;
    assert_eq!(started(&h).len(), 2);
    let second = h
        .store
        .query(captain_core::Core::runs_active)
        .unwrap()
        .into_iter()
        .map(|r| r.run)
        .rfind(|r| r.role == RunRole::Verifier && r.id != first)
        .unwrap();
    ended(&h, &second.id).await;
    until(|| !asks(&h, &id).is_empty()).await;
    let a = asks(&h, &id);
    assert_eq!(a[0].kind, AskKind::Stuck);
    assert!(
        a[0].body.contains("stopped without a verdict"),
        "{}",
        a[0].body
    );
}

#[tokio::test]
async fn a_verifier_that_changes_the_worktree_is_undone_and_checked_again() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    let run = h.ok("task.verify", json!({"id": id})).await["verifierRunId"]
        .as_str()
        .unwrap()
        .to_owned();
    let place = h.domains.worktrees.place(&id).await.unwrap();
    let stray = Path::new(place.path()).join("stray.txt");
    std::fs::write(&stray, "x").unwrap();
    record(&h, &run, &id, json!({"result": "pass", "summary": "ok"})).await;
    until(|| started(&h).len() == 2).await;
    assert!(!stray.exists(), "#175: the change is undone");
    assert_eq!(started(&h).len(), 2, "and the task checked again");
    assert_ne!(intent(&h, &id), TaskIntent::Done);
}

#[test]
fn models_come_from_one_flag_or_the_other() {
    assert_eq!(verifier_models(None, None, "haiku").unwrap(), ["haiku"]);
    assert_eq!(
        verifier_models(Some("opus"), None, "haiku").unwrap(),
        ["opus"]
    );
    let list = ["haiku, sonnet".to_owned(), "opus".to_owned()];
    assert_eq!(
        verifier_models(None, Some(&list), "x").unwrap(),
        ["haiku", "sonnet", "opus"]
    );
    assert!(verifier_models(Some("a"), Some(&list), "x").is_err());
}

/// A subtask of a tree whose leader is live and idle, with the flag on.
async fn led_leaf(h: &Harness) -> (String, String, Caller) {
    let root = task(h).await;
    let leaf = h
        .ok(
            "task.create",
            json!({"title": "leaf", "brief": "do it", "acceptance": "1. it works", "parentId": root}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let caller = h.agent(RunRole::Leader, Some(&root));
    let leader = caller.run.as_ref().unwrap().id.clone();
    to_state(h, &leader, "idle").await;
    (leaf, leader, caller)
}

async fn to_state(h: &Harness, run_id: &str, state: &str) {
    let p = serde_json::from_value(json!({"id": run_id, "to": state, "confidence": "certain"}))
        .unwrap();
    let run = h
        .store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap()
        .run
        .run;
    h.rt.bus.emit(&RunChanged(run));
    settle().await;
}

#[tokio::test]
async fn an_idle_leader_judges_its_leaf_and_keeps_running() {
    let h = Harness::with_vars(&[("CAPTAIN_LEADER_VERIFIES_LEAVES", "1")]).await;
    let (leaf, leader, caller) = led_leaf(&h).await;
    let worker = h.agent(RunRole::Worker, Some(&leaf));
    let v = h.ok("task.get", json!({"id": leaf})).await["task"]["version"].clone();
    h.call_as(
        &worker,
        "task.update",
        json!({"id": leaf, "expectVersion": v, "patch": {"intent": "verify"}}),
        CallOptions::default(),
    )
    .await
    .unwrap();
    let out = h.ok("task.verify", json!({"id": leaf})).await;
    assert_eq!(out["verifierRunId"], leader.as_str());
    assert!(started(&h).is_empty());
    assert!(h.runs.calls().iter().any(|c| matches!(c, RunCall::Send(to, text) if *to == leader && text.contains("capi verdict record --task-id"))));
    to_state(&h, &leader, "working").await;
    h.call_as(
        &caller,
        "verdict.record",
        json!({"taskId": leaf, "result": "pass", "passed": 1, "total": 1, "summary": "holds"}),
        CallOptions::default(),
    )
    .await
    .unwrap();
    settle().await;
    to_state(&h, &leader, "idle").await;
    until(|| intent(&h, &leaf) == TaskIntent::Done).await;
    assert_eq!(intent(&h, &leaf), TaskIntent::Done);
    assert!(!h.runs.calls().contains(&RunCall::Stop(leader)));
}

#[tokio::test]
async fn a_leader_that_ends_its_turn_without_a_verdict_hands_back_to_a_verifier() {
    let h = Harness::with_vars(&[("CAPTAIN_LEADER_VERIFIES_LEAVES", "1")]).await;
    let (leaf, leader, _) = led_leaf(&h).await;
    h.ok("task.verify", json!({"id": leaf})).await;
    to_state(&h, &leader, "working").await;
    to_state(&h, &leader, "idle").await;
    until(|| started(&h).len() == 1).await;
    assert_eq!(started(&h)[0].role, RunRole::Verifier);
    assert!(!h.runs.calls().contains(&RunCall::Stop(leader)));
}

#[tokio::test]
async fn without_the_flag_a_leaf_gets_its_own_verifier() {
    let h = Harness::new(true).await;
    let (leaf, ..) = led_leaf(&h).await;
    h.ok("task.verify", json!({"id": leaf})).await;
    assert_eq!(started(&h)[0].role, RunRole::Verifier);
}
