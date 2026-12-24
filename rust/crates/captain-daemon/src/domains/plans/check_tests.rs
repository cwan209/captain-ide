#![allow(clippy::many_single_char_names)]
use super::*;
use crate::caller::{Caller, CallerRun};
use crate::domain::CallOptions;
use crate::testkit::{Harness, RunCall, settle};
use serde_json::json;

pub(super) async fn split(h: &Harness) -> (String, String) {
    let root = h
        .ok(
            "task.create",
            json!({"title": "root", "brief": "build it", "acceptance": "tests pass"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let child = h
        .ok(
            "task.create",
            json!({"title": "api", "brief": "first the api, then the page", "acceptance": "", "parentId": root}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    (root, child)
}

pub(super) fn starts(h: &Harness) -> Vec<StartRunRequest> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Start(r) => Some(r),
            _ => None,
        })
        .collect()
}

pub(super) fn checker(run_id: &str, task: &str) -> Caller {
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

pub(super) async fn run_state(h: &Harness, run_id: &str, state: RunState) {
    let run = h.store.query(|c| c.run_get(run_id)).unwrap().run;
    h.rt.bus.emit(&RunChanged(Run { state, ..run }));
    settle().await;
}

pub(super) fn notes(h: &Harness, task: &str) -> Vec<String> {
    h.store
        .query(|c| {
            c.task_history(&captain_core::domains::tasks::HistoryParams {
                id: task.to_owned(),
                limit: Some(100),
                cursor: None,
            })
        })
        .unwrap()
        .items
        .into_iter()
        .map(|i| i.text)
        .collect()
}

#[tokio::test]
async fn a_check_leaves_findings_and_a_note_and_never_runs_twice() {
    let h = Harness::new(true).await;
    let (root, child) = split(&h).await;
    let out = h.ok("plan.check", json!({"id": root})).await;
    let run_id = out["runId"].as_str().unwrap().to_owned();
    let req = &starts(&h)[0];
    assert_eq!(req.role, RunRole::Verifier);
    assert_eq!(req.purpose, Some(RunPurpose::PlanCheck));
    assert_eq!(req.model, "haiku");
    let policy = req.policy.clone().unwrap();
    assert_eq!(policy.read_only_cwd, Some(true));
    assert!(
        policy
            .deny_rules
            .unwrap()
            .contains(&"Bash(git commit*)".to_owned())
    );
    assert!(req.brief.contains("first the api, then the page"));
    assert!(req.brief.contains("depends on: nothing"));
    let again = h.user("plan.check", json!({"id": root})).await.unwrap_err();
    assert_eq!(again.code, ErrorCode::Conflict);

    let me = checker(&run_id, &root);
    let call =
        |params: serde_json::Value| h.call_as(&me, "plan.finding", params, CallOptions::default());
    let e = call(json!({"taskId": child, "kind": "order", "field": "brief", "quote": "the page x", "body": "b"}))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Validation);
    let ok = call(json!({"taskId": child, "kind": "order", "field": "brief", "quote": "then the page", "body": "add a dependency"}))
        .await
        .unwrap();
    assert_eq!(ok["findings"], 1);
    let threads = h.ok("comment.list", json!({"rootId": root})).await;
    assert_eq!(threads["threads"][0]["label"], "order");
    assert_eq!(
        threads["threads"][0]["comments"][0]["author"],
        format!("run:{run_id}")
    );

    let done = h
        .call_as(
            &me,
            "plan.checked",
            json!({"summary": "nearly"}),
            CallOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(done["findings"], 1);
    assert!(
        notes(&h, &root)
            .iter()
            .any(|n| n.contains("plan check done: 1 finding. nearly"))
    );
    // The person asked: nobody is told; the run stops once its turn ends.
    run_state(&h, &run_id, RunState::Idle).await;
    assert!(
        h.runs
            .calls()
            .iter()
            .any(|c| *c == RunCall::Stop(run_id.clone()))
    );
    assert!(
        !h.runs
            .calls()
            .iter()
            .any(|c| matches!(c, RunCall::Notify(_) | RunCall::Send(..)))
    );
    // Over: a second check may start, and it is told about the open finding.
    h.ok("plan.check", json!({"id": root})).await;
    assert!(starts(&h)[1].brief.contains("## Already reported"));
}

#[tokio::test]
async fn a_silent_checker_runs_once_more_then_the_check_closes() {
    let h = Harness::new(true).await;
    let (root, _) = split(&h).await;
    let leader = h.agent(RunRole::Leader, Some(&root));
    let out = h
        .call_as(
            &leader,
            "plan.check",
            json!({"id": root}),
            CallOptions::default(),
        )
        .await
        .unwrap();
    let first = out["runId"].as_str().unwrap().to_owned();
    run_state(&h, &first, RunState::Idle).await;
    let s = starts(&h);
    assert_eq!(s.len(), 2);
    assert!(s[1].brief.contains("## Again"));
    let second = h
        .store
        .query(captain_core::Core::runs_active)
        .unwrap()
        .into_iter()
        .map(|r| r.run)
        .rfind(|r| r.role == RunRole::Verifier && r.id != first)
        .unwrap();
    run_state(&h, &second.id, RunState::Exited).await;
    let n = notes(&h, &root);
    assert!(
        n.iter()
            .any(|n| n.contains("plan check stopped without a summary")),
        "{n:?}"
    );
    let leader_run = leader.run.unwrap().id;
    assert!(h.runs.calls().iter().any(|c| matches!(c, RunCall::Send(to, text) if *to == leader_run && text.starts_with("[captain] Plan check of \"root\""))));
}

#[tokio::test]
async fn the_brief_nests_nodes_and_lists_dependencies() {
    let h = Harness::new(true).await;
    let id = |v: serde_json::Value| v["task"]["id"].as_str().unwrap().to_owned();
    let top = id(h
        .ok("task.create", json!({"title": "top", "acceptance": "x"}))
        .await);
    let a = id(h
        .ok("task.create", json!({"title": "a", "parentId": top}))
        .await);
    let b = id(h
        .ok("task.create", json!({"title": "b", "parentId": a}))
        .await);
    let c = id(h
        .ok("task.create", json!({"title": "c", "parentId": top}))
        .await);
    let under_c = id(h
        .ok("task.create", json!({"title": "d", "parentId": c}))
        .await);
    h.ok("task.addDep", json!({"blockerId": b, "blockedId": c}))
        .await;
    let tree = h
        .store
        .query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: Some(top.clone()),
                ..TaskTreeParams::default()
            })
        })
        .unwrap();
    let brief = checker_brief(&top, &tree.nodes, &tree.deps, None, true, &[], "");
    assert!(
        brief.contains(&format!("### {} top", short_id(&top))),
        "{brief}"
    );
    assert!(brief.contains(&format!("#### {} a", short_id(&a))));
    assert!(brief.contains(&format!("##### {} b", short_id(&b))));
    assert!(brief.contains(&format!("depends on: {} b", short_id(&b))));
    // It read as free to start at once (real Claude, 12/24: five wrong findings per plan).
    let block = brief.split(&format!("{} d", short_id(&under_c))).nth(1);
    assert!(
        block.is_some_and(|x| x.trim_start().starts_with(&format!(
            "size: not set · depends on: nothing · waits with its parent for: {} b",
            short_id(&b)
        ))),
        "{brief}"
    );
    assert!(brief.contains("Brief:\n(empty)"));
    assert!(brief.contains("This work has no repository"));
    assert!(!brief.contains("## The plan's prose"));
    assert!(brief.contains("- unclear, too: several numbered acceptance criteria on one line"));
    assert!(brief.contains("ask for each on its own line"));
    assert!(brief.contains("- granularity, too: more than about six subtasks side by side"));
}

/// Its end was told before the check knew the run: the check stayed "already running".
#[tokio::test]
async fn a_checker_that_dies_while_it_is_started_ends_its_check() {
    let h = Harness::new(true).await;
    let (root, _) = split(&h).await;
    h.runs
        .die_at_once
        .store(true, std::sync::atomic::Ordering::Relaxed);
    h.ok("plan.check", json!({"id": root})).await;
    settle().await;
    let n = notes(&h, &root);
    let closed = |n: &String| n.contains("plan check stopped without a summary");
    assert!(n.iter().any(closed), "{n:?}");
    assert_eq!(starts(&h).len(), 2);
    h.ok("plan.check", json!({"id": root})).await;
}
