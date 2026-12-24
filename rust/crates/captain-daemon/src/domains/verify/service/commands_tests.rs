use std::time::Duration;

use captain_core::{AskState, RunRole};
use serde_json::json;

use crate::domains::verify::service::MAX_FAILED_CHECKS;
use crate::domains::verify::service::tests::{asks, config, task};
use crate::testkit::{Harness, RunCall};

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

/// Explored 12/24: a worker that could not mend a failing command handed the same work over nine
/// times in twenty seconds, and each handover took the person's card away.
#[tokio::test]
async fn a_command_that_keeps_failing_comes_to_the_person_and_stays() {
    let h = Harness::with_vars(&[("CAPTAIN_WORKER_HANDOVER", "1")]).await;
    let linted = h.rt.config.home.join("linted");
    let lint = format!("test -e {}", linted.display());
    config(&h, &json!({"verify": {"commands": [lint, "exit 3"]}}));
    let id = task(&h).await;
    h.agent(RunRole::Worker, Some(&id));
    // How often its worker was sent back, and how many cards stand.
    let after = async || {
        h.ok("task.verify", json!({"id": id})).await;
        let calls = h.runs.calls();
        let sent = |c: &&RunCall| matches!(c, RunCall::Send(_, t) if t.contains("Fix this"));
        let open = asks(&h, &id);
        let open = open.iter().filter(|a| a.state == AskState::Open).count();
        (calls.iter().filter(sent).count(), open)
    };
    for round in 1..MAX_FAILED_CHECKS {
        assert_eq!(after().await, (round, 0));
    }
    // It mended that one: the next command starts from nothing.
    std::fs::write(&linted, "").unwrap();
    for round in MAX_FAILED_CHECKS..2 * MAX_FAILED_CHECKS - 1 {
        assert_eq!(after().await, (round, 0));
    }
    assert_eq!(after().await, (2 * MAX_FAILED_CHECKS - 2, 1));
    let card = asks(&h, &id)
        .into_iter()
        .find(|a| a.state == AskState::Open);
    assert!(card.unwrap().body.contains("this comes to you"));
}
