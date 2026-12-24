use captain_core::TaskIntent;
use serde_json::json;

use super::*;
use crate::testkit::{Harness, set_intent};

#[tokio::test]
async fn the_rule_is_asked_about_the_task_as_it_is() {
    let h = Harness::with_vars(&[("CAPTAIN_AUTO_VERIFY", "1")]).await;
    let mut ids = Vec::new();
    for parent in [None, Some(0)] {
        let mut p = json!({"title": "T", "brief": "b", "acceptance": "a", "phase": "approved"});
        if let Some(i) = parent {
            p["parentId"] = json!(ids[i]);
        }
        let v = h.ok("task.create", p).await;
        ids.push(v["task"]["id"].as_str().unwrap().to_owned());
    }
    let rule = |i: usize| h.domains.watchdog.rule_for(&ids[i]).unwrap().unwrap();
    assert!(same(&rule(1), Step::StartWorker));
    assert!(!same(&rule(1), Step::Check));
    assert!(
        !same(&rule(0), Step::HandOver),
        "its subtask is not finished"
    );
    set_intent(&h.store, &ids[1], TaskIntent::Done);
    assert!(same(&rule(0), Step::HandOver));
    set_intent(&h.store, &ids[0], TaskIntent::Verify);
    assert!(!same(&rule(0), Step::HandOver));
    assert_eq!(h.domains.watchdog.rule_for("t_gone").unwrap(), None);
}
