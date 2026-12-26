use std::sync::Arc;

use serde_json::{Value, json};

use super::*;
use crate::domains::scheduler::took::tests::at_work;
use crate::testkit::{Harness, live_run};

async fn task(h: &Harness, more: Value) -> String {
    let mut p = json!({"title": "Import", "brief": "b", "phase": "approved",
        "acceptance": "1. reads a file\n2. shows errors"});
    for (k, v) in more.as_object().unwrap() {
        p[k] = v.clone();
    }
    let t = h.ok("task.create", p).await;
    t["task"]["id"].as_str().unwrap().to_owned()
}

#[tokio::test]
async fn a_leader_hears_once_of_work_far_beyond_its_estimate() {
    let h = Harness::new(true).await;
    let leaders = Leaders::new(Arc::clone(&h.rt), Arc::clone(&h.store), None);
    let root = task(&h, json!({})).await;
    let id = task(&h, json!({"parentId": root, "size": "S"})).await;
    // Nothing to split off, no estimate, and a PR of its own.
    let one = task(
        &h,
        json!({"parentId": root, "size": "S", "acceptance": "it works"}),
    )
    .await;
    let unsized_ = task(&h, json!({"parentId": root})).await;
    let prs = task(&h, json!({"prPerSubtask": true})).await;
    let pr = task(&h, json!({"parentId": prs, "size": "S"})).await;
    for t in [&id, &one, &unsized_, &pr] {
        let run = live_run(&h.store, Some(t), RunRole::Worker).id;
        at_work(&h, &run, RunState::Working, 0);
    }
    h.rt.clock.advance(10 * 60_000);
    assert!(
        !leaders.tell_far_over().unwrap(),
        "twice as long is not yet far"
    );
    h.rt.clock.advance(60_000);
    assert!(leaders.tell_far_over().unwrap());
    {
        let st = leaders.lock();
        let news = &st.notes[&root];
        assert_eq!(news.len(), 1);
        assert!(news[0].wakes);
        assert!(
            news[0]
                .line
                .contains("11 min of work; estimated S (up to 5 min) so far"),
            "{}",
            news[0].line
        );
        assert!(
            news[0]
                .line
                .contains(&format!("capi task split {}", short_id(&id)))
        );
    }
    h.rt.clock.advance(60 * 60_000);
    assert!(!leaders.tell_far_over().unwrap(), "once");
}
