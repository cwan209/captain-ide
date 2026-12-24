use std::time::Duration;

use serde_json::json;

use crate::domains::verify::service::tests::{config, task};
use crate::testkit::Harness;

#[tokio::test]
async fn a_dropped_check_stops_its_commands() {
    let h = Harness::new(true).await;
    let home = &h.rt.config.home;
    let (at_work, went_on) = (home.join("at-work"), home.join("went-on"));
    // Its work is in a child of the shell, as with `make test`.
    let slow = format!(
        "touch {}; (sleep 3; touch {}) & wait",
        at_work.display(),
        went_on.display()
    );
    config(&h, &json!({"verify": {"commands": [slow, "true"]}}));
    let id = task(&h).await;
    let stop = async {
        while !at_work.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
        let patch = json!({"id": id, "expectVersion": v, "patch": {"intent": "blocked"}});
        h.ok("task.update", patch).await;
        std::time::Instant::now()
    };
    let (out, stopped) = tokio::join!(h.ok("task.verify", json!({"id": id})), stop);

    assert!(stopped.elapsed() < Duration::from_secs(2));
    assert!(out["verdict"].is_null() && out["verifierRunId"].is_null());
    tokio::time::sleep(Duration::from_secs(3)).await;
    assert!(!went_on.exists());
    let shown = h.ok("verdict.checks", json!({"taskId": id})).await;
    assert_eq!(shown["commands"], json!([]));
}
