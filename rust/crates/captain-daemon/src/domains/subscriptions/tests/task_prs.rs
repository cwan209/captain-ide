//! `task.prs`: what the task page's PR strip shows.

use super::*;
use crate::domains::subscriptions::pr_links::record_pr;
use crate::testkit::set_intent;

fn snap(extra: Value) -> Value {
    let mut s = json!({"state": "OPEN", "draft": false, "title": "Add login", "checks": null,
        "reviewDecision": null, "mergeable": "MERGEABLE", "headSha": "abc", "comments": []});
    for (k, v) in extra.as_object().unwrap() {
        s[k] = v.clone();
    }
    s
}

const KEY: &str = "acme/app#12";

fn to(h: &H, run: &captain_core::Run, state: captain_core::RunState) {
    let p = captain_core::domains::runs::TransitionParams {
        id: run.id.clone(),
        to: state,
        confidence: captain_core::Confidence::Certain,
        signal: None,
        exit_code: None,
    };
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap();
}

async fn prs(h: &H, id: &str) -> Value {
    h.ok("task.prs", json!({"id": id})).await
}

/// A task whose worker opened PR 12, and the run.
async fn with_pr() -> (H, Task, captain_core::Run) {
    let h = H::new().await;
    let task = create(&h.store, json!({"title": "Login"}));
    let run = live_run(&h.store, Some(&task.id), RunRole::Worker);
    h.watch
        .subscriptions
        .links
        .attach(&task.id, KEY, URL, "opened by its worker")
        .unwrap();
    (h, task, run)
}

#[tokio::test(start_paused = true)]
async fn says_who_is_on_a_failing_check() {
    let (h, task, run) = with_pr().await;
    let r = prs(&h, &task.id).await;
    let p = &r["items"][0];
    assert_eq!((&p["title"], &p["status"]), (&Value::Null, &Value::Null));
    assert_eq!(p["doing"]["state"], "none");
    assert_eq!(p["taskId"], task.id);

    h.observe(&[(KEY, snap(json!({"checks": "PENDING"})))], &[]);
    let p = &prs(&h, &task.id).await["items"][0];
    assert_eq!(p["title"], "Add login");
    assert_eq!(p["doing"]["state"], "watching");

    h.observe(
        &[(KEY, snap(json!({"checks": "FAILURE"})))],
        &[(
            KEY,
            change(
                "pr.ci_failed",
                "ci_failed@abc",
                "CI failed on abc",
                json!({}),
            ),
        )],
    );
    wait().await;
    let d = prs(&h, &task.id).await["items"][0]["doing"].clone();
    assert_eq!((&d["state"], &d["about"]), (&json!("told"), &json!("ci")));
    assert_eq!(d["runId"], run.id);
    to(&h, &run, captain_core::RunState::Working);
    assert_eq!(
        prs(&h, &task.id).await["items"][0]["doing"]["state"],
        "working"
    );
    // The fix is pushed: what it was told about is over, though it still works.
    h.observe(&[(KEY, snap(json!({"checks": "PENDING"})))], &[]);
    let d = prs(&h, &task.id).await["items"][0]["doing"].clone();
    assert_eq!(d["state"], "watching");
    // It fails again and the agent is gone.
    h.observe(&[(KEY, snap(json!({"checks": "FAILURE"})))], &[]);
    to(&h, &run, captain_core::RunState::Exited);
    let d = prs(&h, &task.id).await["items"][0]["doing"].clone();
    assert_eq!((&d["state"], &d["about"]), (&json!("nobody"), &json!("ci")));
}

#[tokio::test(start_paused = true)]
async fn a_finished_trees_pr_is_the_persons_and_shows_on_the_main_task() {
    let h = H::new().await;
    h.watch(json!({"source": "gh", "match": {"kind": {"eq": "pr.conflict"}}, "actions": [{"do": "ask_user"}]}));
    let root = create(&h.store, json!({"title": "Login"}));
    let child = create(&h.store, json!({"title": "SMS", "parentId": root.id}));
    let other = create(&h.store, json!({"title": "Other"}));
    record_pr(&h.store, &child.id, URL);
    record_pr(&h.store, &root.id, URL);
    set_intent(&h.store, &child.id, captain_core::TaskIntent::Done);
    h.observe(
        &[(KEY, snap(json!({"mergeable": "CONFLICTING"})))],
        &[(
            KEY,
            change(
                "pr.conflict",
                "conflict@abc",
                "conflicts with its base",
                json!({}),
            ),
        )],
    );
    wait().await;
    let r = prs(&h, &root.id).await;
    assert_eq!(r["items"].as_array().unwrap().len(), 1);
    let p = &r["items"][0];
    assert_eq!(p["taskId"], child.id);
    let d = &p["doing"];
    assert_eq!(
        (&d["state"], &d["about"]),
        (&json!("you"), &json!("conflict"))
    );
    assert_eq!(d["askId"], h.open_asks()[0].id);
    assert_eq!(prs(&h, &other.id).await, json!({"items": [], "failed": []}));
}

#[tokio::test(start_paused = true)]
async fn a_push_that_failed_is_listed_while_its_card_is_open() {
    let h = H::new().await;
    let task = create(&h.store, json!({"title": "Docs"}));
    let card = |how: &str, text: &str| {
        let p = captain_core::CreateAskParams {
            reason: None,
            options: Vec::new(),
            body: format!("Task {} \"Docs\"{how}{text}", task.id),
            task_id: Some(task.id.clone()),
            run_id: None,
            kind: Some(captain_core::AskKind::Event),
            route_to: Some("user".into()),
            request_id: None,
        };
        h.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
            .unwrap();
    };
    let passed = " passed verification. ";
    card(
        crate::domains::git::ship::UNVERIFIED_MARK,
        "Could not push captain/t_1 to origin: remote: denied",
    );
    card(
        passed,
        "Pushed captain/t_1, but gh could not open a PR: not logged in",
    );
    card(
        passed,
        "There is no PR host, so Captain merges finished work into main itself, but",
    );
    let mut got: Vec<(String, String)> = prs(&h, &task.id).await["failed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| {
            assert_eq!(f["branch"], "captain/t_1");
            let s = |k: &str| f[k].as_str().unwrap().to_owned();
            (s("step"), s("reason"))
        })
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            ("open".to_owned(), "not logged in".to_owned()),
            ("push".to_owned(), "remote: denied".to_owned())
        ]
    );
}
