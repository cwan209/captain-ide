#![allow(clippy::unwrap_used)]
use captain_core::AskKind;
use captain_core::BrowserRecordParams;
use serde_json::json;

use super::super::tests::{asks, ended, record, started, task, until};
use crate::testkit::Harness;

fn newest(h: &Harness) -> String {
    let runs = h.store.query(captain_core::Core::runs_active).unwrap();
    let mut verifiers = runs.into_iter().map(|r| r.run);
    let last = verifiers.rfind(|r| r.role == super::RunRole::Verifier);
    last.unwrap().id
}

#[tokio::test]
async fn a_silent_verifier_is_asked_then_replaced_then_the_person_hears() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    h.ok("task.verify", json!({"id": id})).await;
    let first = newest(&h);
    ended(&h, &first).await;
    until(|| started(&h).len() == 2).await;
    let asked = started(&h).pop().unwrap().resume.unwrap();
    assert_eq!(asked.from, first);
    assert!(asked.note.unwrap().contains("capi verdict record"));
    until(|| newest(&h) != first).await;
    let second = newest(&h);
    ended(&h, &second).await;
    until(|| started(&h).len() == 3).await;
    assert_eq!(started(&h).pop().unwrap().resume, None, "a fresh one");
    until(|| newest(&h) != second).await;
    assert!(asks(&h, &id).is_empty());
    ended(&h, &newest(&h)).await;
    until(|| !asks(&h, &id).is_empty()).await;
    let a = asks(&h, &id);
    assert_eq!(a[0].kind, AskKind::Stuck);
    assert!(a[0].body.contains("stopped without a verdict"), "{a:?}");
    assert_eq!(started(&h).len(), 3);
}

/// What it did before it was asked is its own: it need not open the site again.
#[tokio::test]
async fn the_one_that_is_asked_has_done_what_it_did_before() {
    let h = Harness::new(true).await;
    let id = task(&h).await;
    h.ok("task.verify", json!({"id": id})).await;
    let first = newest(&h);
    let payload = json!({"tabId": "b_1", "url": "http://localhost:3000/", "action": "click"});
    let p = BrowserRecordParams {
        kind: "browser.acted".into(),
        root_task_id: id.clone(),
        payload: serde_json::from_value(payload).unwrap(),
    };
    h.store
        .command_as(&format!("run:{first}"), |c, ctx| c.browser_record(ctx, &p))
        .unwrap();
    ended(&h, &first).await;
    until(|| newest(&h) != first).await;
    let second = newest(&h);
    assert_eq!(h.domains.verify.did(&second).unwrap().len(), 1);
    record(&h, &second, &id, json!({"result": "pass", "summary": "ok"})).await;
    assert_eq!(started(&h).len(), 2, "nobody checks it again");
}
