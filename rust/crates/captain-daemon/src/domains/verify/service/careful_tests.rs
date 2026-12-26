use serde_json::{Value, json};

use super::super::tests::{config, record, started};
use super::*;
use crate::testkit::Harness;

fn pass(summary: &str) -> RecordParams {
    serde_json::from_value(json!({"result": "pass", "summary": summary})).unwrap()
}

#[test]
fn a_pass_names_what_it_made_go_wrong() {
    check(&pass(TRIES)).unwrap();
    let chinese = "全部满足\nDetails:\nTried 锁定的文件：held，其余照移\nTried 只读文件夹：held\nTried 中途停掉：held";
    check(&pass(chinese)).unwrap();
    let few = "all 1 criteria hold\n- Tried a locked file: held\n- Tried a locked file: held\n- I tried hard: held";
    let no = check(&pass(few)).unwrap_err();
    assert!(no.body.message.contains("names 1 of at least 3"), "{no:?}");
    let unsaid = TRIES.replace("locked file: held,", "locked file: stuck,");
    let no = check(&pass(&unsaid)).unwrap_err();
    assert!(no.body.message.contains("names 2 of at least 3"), "{no:?}");
    let accepted = TRIES.replace("locked file: held,", "locked file: accepted,");
    check(&pass(&accepted)).unwrap();
    let partial = json!({"result": "partial", "summary": "- [fail] a locked file: it stops"});
    check(&serde_json::from_value(partial).unwrap()).unwrap();
}

#[test]
fn a_fault_no_criterion_names_does_not_pass() {
    for line in [
        "- Tried a locked file: fault, the rest stays behind",
        "* `Tried` x: 409: fault",
        "- Tried 锁定的文件：**fault**，后面的都不动",
    ] {
        let no = check(&pass(&format!("{TRIES}\n{line}"))).unwrap_err();
        assert!(no.body.message.contains("does not pass"), "{line}");
    }
    let fine = format!("{TRIES}\n- Tried a default folder: held, no fault");
    check(&pass(&fine)).unwrap();
}

async fn new(h: &Harness, title: &str, parent: Option<&str>, own: bool) -> String {
    let mut p = json!({"title": title, "brief": "b", "acceptance": "1. it works", "phase": "approved",
        "effort": "low"});
    if let Some(parent) = parent {
        p["parentId"] = json!(parent);
    }
    let task = h.ok("task.create", p).await["task"].clone();
    if own {
        let v = task["version"].clone();
        let p = json!({"id": task["id"], "expectVersion": v, "patch": {"verify": "own"}});
        h.ok("task.update", p).await;
    }
    task["id"].as_str().unwrap().to_owned()
}

async fn check_of(h: &Harness, id: &str) -> crate::run_control::StartRunRequest {
    h.ok("task.verify", json!({"id": id})).await;
    started(h).pop().unwrap()
}

#[tokio::test]
async fn work_that_can_lose_something_gets_a_stronger_check() {
    let h = Harness::new(true).await;
    let (library, shop) = (
        new(&h, "library", None, false).await,
        new(&h, "shop", None, false).await,
    );
    let mover = new(&h, "mover", Some(&library), true).await;
    let page = new(&h, "page", Some(&library), false).await;

    let run = check_of(&h, &mover).await;
    assert_eq!((run.model.as_str(), run.effort), ("sonnet", None));
    assert!(run.brief.contains(ALONE), "{}", run.brief);
    // The last look before the person, at a tree with such a part.
    let run = check_of(&h, &library).await;
    assert_eq!(run.model, "opus");
    let told = run.brief.split(WHOLE).nth(1).unwrap();
    assert!(told.trim_start().starts_with("- mover\n\nTake"), "{told}");

    for id in [&page, &shop] {
        let run = check_of(&h, id).await;
        assert_eq!(run.model, "haiku");
        assert!(!run.brief.contains("make it go wrong"), "{}", run.brief);
    }
}

#[tokio::test]
async fn the_persons_choice_of_a_model_stands() {
    let h = Harness::new(true).await;
    config(&h, &json!({"agents": {"models": {"verifier": "opus"}}}));
    let id = new(&h, "mover", None, true).await;
    assert_eq!(check_of(&h, &id).await.model, "opus");
}

#[tokio::test]
async fn its_verdict_is_refused_until_something_went_wrong() {
    let h = Harness::new(true).await;
    let id = new(&h, "mover", None, true).await;
    let out: Value = h.ok("task.verify", json!({"id": id})).await;
    let run = out["verifierRunId"].as_str().unwrap().to_owned();
    let verdict =
        |summary: &str| json!({"result": "pass", "passed": 1, "total": 1, "summary": summary});
    let p: RecordParams = serde_json::from_value(verdict("all 1 criteria hold")).unwrap();
    let no = h.domains.verify.record_from_verifier(&run, &p).unwrap_err();
    assert_eq!(no.code(), ErrorCode::Validation);
    record(&h, &run, &id, verdict(TRIES)).await;
}
