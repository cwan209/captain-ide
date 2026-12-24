use std::time::Duration;

use captain_adapters::ToolTalk;
use captain_core::{AskKind, RunRole};
use serde_json::json;
use tokio::time::Instant;

use super::super::tests::{asks, started, task, until};
use super::{Doing, NOTHING_NEW};
use crate::testkit::Harness;

fn call(d: &mut Doing, what: &str, result: &str, from: Instant, to: Instant) {
    let id = "u1".to_owned();
    let what = what.to_owned();
    d.hear(
        &ToolTalk::Starts {
            id: id.clone(),
            what,
        },
        from,
    );
    let result = result.to_owned();
    d.hear(&ToolTalk::Ends { id, result }, to);
}

#[test]
fn a_running_suite_and_a_new_answer_are_progress_and_a_repeated_one_is_not() {
    let start = Instant::now();
    let at = |min: u64| start + Duration::from_secs(min * 60);
    let mut d = Doing::new(start);
    let starts = ToolTalk::Starts {
        id: "u0".into(),
        what: "Bash: make test".into(),
    };
    d.hear(&starts, at(1));
    assert!(!d.stands_still(at(50), NOTHING_NEW));
    assert_eq!(d.says(at(50)), "50 min; `Bash: make test` for 49 min now");
    let result = "exit 2".to_owned();
    d.hear(
        &ToolTalk::Ends {
            id: "u0".into(),
            result,
        },
        at(50),
    );
    assert!(!d.stands_still(at(61), NOTHING_NEW));
    for min in 51..=61 {
        call(&mut d, "Bash: docker ps", "refused", at(min), at(min));
    }
    // The first answer was new.
    assert!(!d.stands_still(at(62), NOTHING_NEW));
    assert!(d.stands_still(at(64), NOTHING_NEW));
    call(&mut d, "Bash: docker ps", "two containers", at(64), at(64));
    assert!(!d.stands_still(at(65), NOTHING_NEW));
}

/// The live verifier takes its brief up.
fn works(h: &Harness) {
    let active = h.store.query(captain_core::Core::runs_active).unwrap();
    let mut runs = active.into_iter().map(|r| r.run);
    let run = runs.rfind(|r| r.role == RunRole::Verifier).unwrap();
    let p = json!({"id": run.id, "to": "working", "confidence": "certain", "signal": "hook"});
    let p = serde_json::from_value(p).unwrap();
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap();
}

#[tokio::test]
async fn one_that_gets_nowhere_is_replaced_once_and_then_the_person_hears_of_it() {
    let h = Harness::with_vars(&[("CAPTAIN_TEST_VERIFY_STILL_MS", "300")]).await;
    let id = task(&h).await;
    h.ok("task.verify", json!({"id": id})).await;
    works(&h);
    until(|| started(&h).len() == 2).await;
    works(&h);
    let second = started(&h).pop().unwrap();
    assert_eq!(second.role, RunRole::Verifier);
    assert!(second.brief.contains("An earlier verifier got nowhere"));
    until(|| !asks(&h, &id).is_empty()).await;
    let a = asks(&h, &id);
    assert_eq!((a.len(), a[0].kind), (1, AskKind::Stuck));
    assert!(
        a[0].body
            .contains("stopped without a verdict. It had done nothing"),
        "{}",
        a[0].body
    );
    assert_eq!(started(&h).len(), 2);
}
