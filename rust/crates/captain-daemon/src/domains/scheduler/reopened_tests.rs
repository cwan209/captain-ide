//! Which agent goes on with a task that is open again.

use captain_core::TaskIntent;

use super::*;
use crate::testkit::{create, set_intent_as};

fn again(h: &Harness) -> Vec<String> {
    h.runs
        .calls()
        .into_iter()
        .filter_map(|c| match c {
            RunCall::Again(prev) => Some(prev),
            _ => None,
        })
        .collect()
}

#[tokio::test]
async fn a_person_opening_it_again_gives_it_back_to_its_agent() {
    let h = Harness::new(true).await;
    let root = create(&h.store, json!({ "title": "Tree" })).id;
    let id = create(&h.store, json!({ "title": "Part", "parentId": root })).id;
    let s = scheduler(&h, 3);
    let worker = || {
        let runs = h.store.query(|c| next_step::last_worker(c, &id));
        runs.unwrap().unwrap().id
    };
    let end = |run: String| {
        let p = captain_core::domains::runs::TransitionParams {
            id: run,
            to: RunState::Exited,
            confidence: captain_core::Confidence::Certain,
            signal: None,
            exit_code: Some(Some(0)),
        };
        h.store
            .command_as("system", |c, ctx| c.run_transition(ctx, &p))
            .unwrap();
    };
    s.pass().await;
    assert!(again(&h).is_empty(), "its first agent");
    let first = worker();
    end(first.clone());
    set_intent_as(&h.store, "user", &id, TaskIntent::Done);
    set_intent_as(&h.store, "user", &id, TaskIntent::Todo);
    s.pass().await;
    assert_eq!(again(&h), [first]);
    end(worker());
    s.pass().await;
    assert_eq!(again(&h).len(), 1, "once for each time it is opened");
}

/// Its leader stops the worker that has just handed it over, and wants it done again.
#[tokio::test]
async fn a_leader_taking_it_out_of_its_check_gives_it_back_to_its_agent() {
    for (signal, by, goes_on) in [
        (None, "leader", true),
        (None, "user", true),
        // The daemon answers a check itself, and an agent the person stopped stays stopped.
        (None, "system", false),
        (Some("person:stop"), "leader", false),
    ] {
        let h = Harness::new(true).await;
        let root = create(&h.store, json!({ "title": "Tree" })).id;
        let id = create(&h.store, json!({ "title": "Part", "parentId": root })).id;
        let s = scheduler(&h, 3);
        s.pass().await;
        let worker = h.store.query(|c| next_step::last_worker(c, &id));
        let worker = worker.unwrap().unwrap().id;
        set_intent_as(&h.store, &format!("run:{worker}"), &id, TaskIntent::Verify);
        let p = captain_core::domains::runs::TransitionParams {
            id: worker.clone(),
            to: RunState::Killed,
            confidence: captain_core::Confidence::Certain,
            signal: signal.map(Into::into),
            exit_code: Some(Some(0)),
        };
        h.store
            .command_as("system", |c, ctx| c.run_transition(ctx, &p))
            .unwrap();
        let by = match by {
            "leader" => "run:r_leader",
            by => by,
        };
        set_intent_as(&h.store, by, &id, TaskIntent::Todo);
        s.pass().await;
        let expected = if goes_on { vec![worker] } else { vec![] };
        assert_eq!(again(&h), expected, "{signal:?} {by}");
    }
}
