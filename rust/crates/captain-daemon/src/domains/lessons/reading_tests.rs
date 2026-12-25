use std::os::unix::fs::PermissionsExt as _;
use std::path::PathBuf;
use std::time::Duration;

use captain_core::domains::lessons::{NewLesson, ProposeParams};
use captain_core::{ReadEventsParams, RunRole, TaskIntent};
use serde_json::{Value, json};

use crate::domain::CallOptions;
use crate::domains::report::improve::gather_tests::{ran, taking};
use crate::testkit::{Harness, commit_file, set_intent};

const ON: &str = "{}";
const OFF: &str = r#"{"lessons":{"enabled":false}}"#;

/// A daemon that reads at once, and whose `claude` writes down what it was asked and prints the
/// file `answer`, as JSON the way `claude -p` does.
async fn home() -> Harness {
    let dir = tempfile::tempdir().unwrap().keep();
    let claude = dir.join("claude");
    let h = Harness::with_vars(&[
        ("CAPTAIN_LESSONS", "1"),
        ("CAPTAIN_LESSONS_SWEEP_S", "0.05"),
        ("CAPTAIN_LESSONS_SETTLE_S", "0.001"),
        ("CAPTAIN_LESSONS_PAUSE_S", "0.01"),
        ("CAPTAIN_CLAUDE_PATH", claude.to_str().unwrap()),
        ("HOME", dir.to_str().unwrap()),
        ("PATH", &std::env::var("PATH").unwrap()),
    ])
    .await;
    std::fs::create_dir_all(&h.rt.config.home).unwrap();
    let script = "#!/bin/sh\ncd \"$HOME\" || exit 1\necho x >>calls\ncat >asked\ncat answer\n";
    std::fs::write(&claude, script).unwrap();
    std::fs::set_permissions(&claude, std::fs::Permissions::from_mode(0o755)).unwrap();
    h
}

fn there(h: &Harness, file: &str) -> PathBuf {
    PathBuf::from(h.rt.config.var("HOME").unwrap()).join(file)
}

fn calls(h: &Harness) -> usize {
    std::fs::read_to_string(there(h, "calls")).map_or(0, |s| s.lines().count())
}

fn answers(h: &Harness, lessons: &Value) {
    let text = json!({ "lessons": lessons }).to_string();
    let printed = json!({ "is_error": false, "result": text, "total_cost_usd": 0.04 });
    std::fs::write(there(h, "answer"), printed.to_string()).unwrap();
}

fn switch(h: &Harness, config: &str) {
    std::fs::write(h.rt.config.home.join("config.json"), config).unwrap();
}

/// A finished task the person had commented on.
async fn finished(h: &Harness, title: &str, comment: Option<&str>) -> String {
    let p = json!({ "title": title, "phase": "approved", "brief": "b", "acceptance": "a" });
    let made = h.ok("task.create", p).await;
    let id = made["task"]["id"].as_str().unwrap().to_owned();
    if let Some(body) = comment {
        let p = json!({ "taskId": id, "field": "brief", "quote": "b", "body": body });
        h.ok("comment.add", p).await;
    }
    set_intent(&h.store, &id, TaskIntent::Done);
    h.rt.clock.advance(1000);
    id
}

fn log(h: &Harness) -> String {
    let all = ReadEventsParams::default();
    let page = h.store.query(|c| c.read_events(&all)).unwrap();
    serde_json::to_string(&page).unwrap()
}

async fn until(what: &str, mut ok: impl FnMut() -> bool) {
    for _ in 0..200 {
        if ok() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("never: {what}");
}

fn unread(h: &Harness) -> usize {
    let all = h.store.query(|c| c.lesson_unread("9999")).unwrap();
    all.len()
}

async fn list(h: &Harness) -> Vec<Value> {
    let l = h.ok("lesson.list", json!({})).await;
    l["items"].as_array().unwrap().clone()
}

#[tokio::test]
async fn off_nothing_is_read_and_turning_it_on_is_about_later_tasks() {
    let h = home().await;
    switch(&h, OFF);
    finished(&h, "Before", Some("Prices with A$")).await;
    until("passed over", || unread(&h) == 0).await;
    switch(&h, ON);
    tokio::time::sleep(Duration::from_millis(400)).await;
    assert_eq!(calls(&h), 0);
}

#[tokio::test]
async fn a_finished_task_is_read_and_its_lessons_are_kept() {
    let h = home().await;
    commit_file(&h.ws, "README.md", "Run it with make.");
    answers(
        &h,
        &json!([
            { "kind": "rule", "title": "Prices", "body": "Write A$.", "evidence": "Prices with A$" },
            { "kind": "rule", "title": "Tabs", "body": "Use tabs.", "evidence": "tabs, please" },
        ]),
    );
    switch(&h, ON);
    finished(&h, "Quiet", None).await;
    until("the quiet one", || unread(&h) == 0).await;
    assert_eq!(calls(&h), 0, "nothing to learn from it");
    finished(&h, "Menu", Some("Prices with A$")).await;
    until("read", || unread(&h) == 0).await;
    let all = list(&h).await;
    assert_eq!(all.len(), 1, "nobody asked for tabs: {all:?}");
    assert_eq!(all[0]["state"], "kept");
    assert_eq!(all[0]["repo"], json!(h.ws.canonicalize().unwrap()));
    let asked = std::fs::read_to_string(there(&h, "asked")).unwrap();
    assert!(asked.contains("Run it with make.") && asked.contains("Prices with A$"));
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(calls(&h), 1, "once");
    let log = log(&h);
    assert!(
        log.contains("1 noted for later tasks in this repository; drop what you do not want in the Library ($0.04)"),
        "{log}"
    );
}

/// Counted for free, asked about once, and not for agents.
#[tokio::test]
async fn a_step_that_finished_tasks_repeat_is_noted_as_a_script() {
    let h = home().await;
    commit_file(&h.ws, "README.md", "Run it with make.");
    let script =
        json!({ "step": "S1", "title": "Sign in with one script", "body": "It opens the page." });
    let text = json!({ "scripts": [script] }).to_string();
    let printed = json!({ "is_error": false, "result": text, "total_cost_usd": 0.02 });
    std::fs::write(there(&h, "answer"), printed.to_string()).unwrap();
    switch(&h, ON);
    for (i, title) in ["Menu", "Till", "Tables"].iter().enumerate() {
        let p = json!({ "title": title, "phase": "approved", "brief": "b", "acceptance": "a" });
        let made = h.ok("task.create", p).await;
        let id = made["task"]["id"].as_str().unwrap().to_owned();
        let signs_in = Some("npm run seed; capi browser open /login");
        ran(
            &h,
            &id,
            RunRole::Worker,
            &[
                taking(5, 9, None, 0),
                taking(10, 9, signs_in, 140),
                taking(160, 9, signs_in, 100),
            ],
        );
        set_intent(&h.store, &id, TaskIntent::Done);
        h.rt.clock.advance(1000);
        until("read", || unread(&h) == 0).await;
        // Twice is chance.
        assert_eq!(calls(&h), usize::from(i == 2), "{title}");
    }
    let all = list(&h).await;
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0]["kind"], "script");
    assert_eq!(all[0]["taskTitle"], "Tables");
    let evidence = all[0]["evidence"].as_str().unwrap();
    assert!(
        evidence.starts_with("capi browser in 3 agent runs, 12 minutes"),
        "{evidence}"
    );
    let repo = all[0]["repo"].as_str().unwrap();
    let given = h.store.query(|c| c.lesson_kept(repo)).unwrap();
    assert!(given.is_empty(), "{given:?}");
    let worker = h.agent(RunRole::Worker, all[0]["taskId"].as_str());
    let seen = h.call_as(&worker, "lesson.list", json!({}), CallOptions::default());
    assert_eq!(seen.await.unwrap()["items"], json!([]));
    assert!(log(&h).contains("Lessons: 1 repeated by agents that could be a script; the Library makes a task of it ($0.02)."));
    finished(&h, "Later", None).await;
    until("read", || unread(&h) == 0).await;
    assert_eq!(calls(&h), 1, "asked about once");
}

#[tokio::test]
async fn it_gives_up_on_a_task_the_model_does_not_answer_for() {
    let h = home().await;
    let said = r#"{"is_error":true,"result":"Prompt is too long"}"#;
    std::fs::write(there(&h, "answer"), said).unwrap();
    switch(&h, ON);
    finished(&h, "Menu", Some("Prices with A$")).await;
    until("given up", || unread(&h) == 0).await;
    assert_eq!(calls(&h), 3);
    tokio::time::sleep(Duration::from_millis(200)).await;
    let log = log(&h);
    assert!(
        log.contains("could not read this task: Prompt is too long"),
        "{log}"
    );
}

#[tokio::test]
async fn a_usage_limit_costs_no_task_its_lessons() {
    let h = home().await;
    let said = r#"{"is_error":true,"result":"You've hit your limit"}"#;
    std::fs::write(there(&h, "answer"), said).unwrap();
    switch(&h, ON);
    finished(&h, "Menu", Some("Prices with A$")).await;
    // Longer than a task that cannot be read is tried.
    until("tried", || calls(&h) > 3).await;
    assert_eq!(unread(&h), 1);
    answers(
        &h,
        &json!([{ "kind": "rule", "title": "Prices", "body": "Write A$.", "evidence": "Prices with A$" }]),
    );
    until("read", || unread(&h) == 0).await;
    assert_eq!(list(&h).await.len(), 1);
}

#[tokio::test]
async fn a_dropped_lesson_does_not_come_back_when_the_task_goes_on() {
    let h = home().await;
    let prices = json!({ "kind": "rule", "title": "Prices", "body": "Write A$.", "evidence": "Prices with A$" });
    answers(&h, &json!([prices]));
    switch(&h, ON);
    let id = finished(&h, "Menu", Some("Prices with A$")).await;
    until("read", || unread(&h) == 0).await;
    let found = list(&h).await;
    h.ok("lesson.drop", json!({ "id": found[0]["id"] })).await;
    let dates = json!({ "kind": "rule", "title": "Dates", "body": "Day first.", "evidence": "Dates as 24 Dec" });
    answers(&h, &json!([prices, dates]));
    set_intent(&h.store, &id, TaskIntent::Todo);
    h.rt.clock.advance(1000);
    let p = json!({ "taskId": id, "field": "brief", "quote": "b", "body": "Dates as 24 Dec" });
    h.ok("comment.add", p).await;
    set_intent(&h.store, &id, TaskIntent::Done);
    h.rt.clock.advance(1000);
    until("read again", || calls(&h) == 2 && unread(&h) == 0).await;
    let titles: Vec<Value> = list(&h).await.iter().map(|l| l["title"].clone()).collect();
    assert_eq!(titles, ["Dates"]);
}

/// Repeats and lessons about code that is gone go once a week, and the person can have them back.
#[tokio::test]
async fn once_a_week_the_lessons_are_tidied_up() {
    let h = home().await;
    commit_file(&h.ws, "till.js", "function total() {}");
    let from = finished(&h, "Menu", None).await;
    until("the quiet one", || unread(&h) == 0).await;
    let note = |title: &str, body: &str| {
        let p = ProposeParams {
            task_id: from.clone(),
            repo: h.ws.canonicalize().unwrap().display().to_string(),
            read_at: h.rt.clock.now_iso(),
            lessons: vec![NewLesson {
                kind: "fact".into(),
                title: title.into(),
                body: body.into(),
                evidence: String::new(),
            }],
        };
        h.store
            .command_as("system", |c, ctx| c.lesson_propose(ctx, &p))
            .unwrap();
        h.rt.clock.advance(1000);
    };
    note("Old till", "`oldTotal` counts twice.");
    note("Till", "`total` rounds to 5 cents.");
    let text = json!({ "remove": [
        { "lesson": 2, "why": "gone", "say": "oldTotal is gone" },
        { "lesson": 1, "why": "gone", "say": "wrong: total is there" },
    ] });
    let printed = json!({ "is_error": false, "result": text.to_string(), "total_cost_usd": 0.02 });
    std::fs::write(there(&h, "answer"), printed.to_string()).unwrap();
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(calls(&h), 0, "not in the first week");
    h.rt.clock.advance(8 * 24 * 3600 * 1000);
    until("tidied", || calls(&h) == 1).await;
    let removed = || async {
        let l = h.ok("lesson.list", json!({ "state": "removed" })).await;
        l["items"].as_array().unwrap().clone()
    };
    for _ in 0..100 {
        if !removed().await.is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let gone = removed().await;
    assert_eq!(gone.len(), 1);
    assert_eq!(gone[0]["title"], "Old till");
    assert_eq!(gone[0]["removedWhy"], "oldTotal is gone");
    assert_eq!(list(&h).await.len(), 1);
    let asked = std::fs::read_to_string(there(&h, "asked")).unwrap();
    assert!(
        asked.contains("`oldTotal`: NOT IN THE REPOSITORY"),
        "{asked}"
    );
    assert!(
        asked.contains("`total`: till.js:1:function total() {}"),
        "{asked}"
    );
    h.ok("lesson.keep", json!({ "id": gone[0]["id"] })).await;
    assert_eq!(list(&h).await.len(), 2);
    h.rt.clock.advance(8 * 24 * 3600 * 1000);
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(calls(&h), 1, "no new one, so nothing to do");
}
