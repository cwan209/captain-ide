use captain_core::domains::lessons::{NewLesson, ProposeParams};
use captain_core::{RunRole, TaskIntent};
use serde_json::{Value, json};

use super::super::tests::{intent, record, started, task};
use super::check;
use crate::domains::lessons::{LESSONS_WITHOUT_A_MODEL, giving};
use crate::domains::verify::service::RecordParams;
use crate::testkit::{Harness, create};

fn verdict(result: &str, summary: &str) -> RecordParams {
    serde_json::from_value(json!({
        "result": result, "passed": 1, "total": 1, "summary": summary
    }))
    .unwrap()
}

#[test]
fn a_verdict_accounts_for_each_lesson() {
    let all =
        "all 1 criteria hold\nDetails: Lesson 1, Prices: followed\nLesson 2, Dates: does not apply";
    assert!(check(2, &verdict("pass", all)).is_ok());
    assert!(check(0, &verdict("pass", "all 1 criteria hold")).is_ok());
    let e = check(3, &verdict("pass", all)).unwrap_err();
    assert!(e.body.message.ends_with("lesson 3"), "{}", e.body.message);
    assert!(check(1, &verdict("pass", "Lesson 12: followed")).is_err());
    let broken = "- [fail] lesson \"Prices\": AUD\nDetails: Lesson 1, Prices: not followed";
    assert!(check(1, &verdict("pass", broken)).is_err());
    assert!(check(1, &verdict("partial", broken)).is_ok());
}

/// A task in the workspace whose worker got one lesson.
async fn with_lesson(h: &Harness) -> String {
    let from = create(&h.store, json!({ "title": "Earlier" }));
    let p = ProposeParams {
        task_id: from.id,
        repo: h.ws.canonicalize().unwrap().display().to_string(),
        read_at: h.rt.clock.now_iso(),
        lessons: vec![NewLesson {
            kind: "rule".into(),
            title: "Prices with A$".into(),
            body: "Write A$, never AUD.".into(),
            evidence: "A$".into(),
        }],
    };
    h.store
        .command_as("system", |c, ctx| c.lesson_propose(ctx, &p))
        .unwrap();
    let id = task(h).await;
    let brief = giving::hand(&h.rt, &h.store, &id, RunRole::Worker)
        .await
        .unwrap();
    assert!(brief.contains("say in your evidence"), "{brief}");
    id
}

async fn check_of(h: &Harness, id: &str) -> (String, String) {
    let out = h.ok("task.verify", json!({"id": id})).await;
    let run = out["verifierRunId"].as_str().unwrap().to_owned();
    (run, started(h).pop().unwrap().brief)
}

#[tokio::test]
async fn a_lesson_nobody_followed_keeps_a_task_from_passing() {
    let h = Harness::with_vars(&LESSONS_WITHOUT_A_MODEL).await;
    let id = with_lesson(&h).await;
    let (run, brief) = check_of(&h, &id).await;
    assert!(brief.contains("1. **Prices with A$** Write A$, never AUD."));
    assert!(brief.contains("they take no place in --passed and --total"));
    let summary = "- [pass] it works\n- [fail] lesson \"Prices with A$\": the menu says AUD\nDetails: Lesson 1, Prices with A$: not followed";
    let v: Value = json!({"result": "partial", "passed": 1, "total": 1, "summary": summary});
    record(&h, &run, &id, v).await;
    assert_ne!(intent(&h, &id), TaskIntent::Done);
}

#[tokio::test]
async fn a_task_that_got_none_or_with_lessons_off_is_checked_as_before() {
    let h = Harness::with_vars(&LESSONS_WITHOUT_A_MODEL).await;
    let id = task(&h).await;
    assert!(!check_of(&h, &id).await.1.contains("Lesson"));
    let h = Harness::with_vars(&LESSONS_WITHOUT_A_MODEL).await;
    let id = with_lesson(&h).await;
    std::fs::create_dir_all(&h.rt.config.home).unwrap();
    let off = r#"{"lessons":{"enabled":false}}"#;
    std::fs::write(h.rt.config.home.join("config.json"), off).unwrap();
    assert!(!check_of(&h, &id).await.1.contains("Lesson"));
}
