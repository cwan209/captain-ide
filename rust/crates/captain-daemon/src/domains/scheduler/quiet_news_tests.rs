//! News that needs nothing from the leader does not wake it, and is not lost either.

use captain_core::TaskIntent;

use super::*;
use crate::testkit::set_intent_as;

struct Led {
    h: Harness,
    leaders: Leaders,
    a: String,
    seen: std::cell::Cell<i64>,
}

impl Led {
    async fn new() -> Self {
        let h = Harness::new(true).await;
        let (_, a, _) = plan(&h).await;
        let verify = Some(Arc::clone(&h.domains.verify));
        let leaders = Leaders::new(Arc::clone(&h.rt), Arc::clone(&h.store), verify);
        leaders.pass().await.unwrap();
        let seen = h.store.query(captain_core::Core::last_seq).unwrap().into();
        Self {
            h,
            leaders,
            a,
            seen,
        }
    }

    /// What the leader was told about everything since the last call.
    async fn told(&self) -> Vec<String> {
        let events =
            crate::events::EventLog::read(&*self.h.store, self.seen.get().try_into().unwrap());
        self.seen
            .set(self.h.store.query(captain_core::Core::last_seq).unwrap());
        let events: Vec<Arc<Value>> = events.unwrap().into_iter().map(|e| e.json).collect();
        self.leaders.observe(&events).unwrap();
        let before = sent(&self.h).len();
        self.leaders.pass().await.unwrap();
        sent(&self.h)
            .into_iter()
            .skip(before)
            .map(|(_, t)| t)
            .collect()
    }
}

#[tokio::test]
async fn a_check_that_starts_by_itself_wakes_no_leader_until_there_is_a_result() {
    let l = Led::new().await;
    let worker = l.h.agent(RunRole::Worker, Some(&l.a)).run.unwrap().id;
    set_intent_as(&l.h.store, "system", &l.a, TaskIntent::Verify);
    assert_eq!(l.told().await, [""; 0]);
    stopped(&l.h, &worker);
    assert_eq!(l.told().await, [""; 0], "its work is over");

    set_intent_as(&l.h.store, "system", &l.a, TaskIntent::Done);
    let told = l.told().await;
    assert_eq!(told.len(), 1, "{told:?}");
    let at = |what: &str| {
        told[0]
            .find(what)
            .unwrap_or_else(|| panic!("{what}: {told:?}"))
    };
    assert!(at("\"a\" is now verify.") < at("on \"a\" stopped (killed)"));
    assert!(at("on \"a\" stopped (killed)") < at("\"a\" is now done."));
    assert_eq!(l.told().await, [""; 0], "told once");
}

#[tokio::test]
async fn a_worker_that_stopped_wakes_the_leader_when_work_is_left_or_the_person_did_it() {
    let l = Led::new().await;
    let died = l.h.agent(RunRole::Worker, Some(&l.a)).run.unwrap().id;
    stopped(&l.h, &died);
    assert_eq!(l.told().await.len(), 1, "work is left");

    let by_hand = l.h.agent(RunRole::Worker, Some(&l.a)).run.unwrap().id;
    set_intent_as(&l.h.store, "system", &l.a, TaskIntent::Verify);
    assert_eq!(l.told().await, [""; 0]);
    *l.h.runs.stopped_by_person.lock().unwrap() = Some(by_hand.clone());
    stopped(&l.h, &by_hand);
    let told = l.told().await;
    assert_eq!(told.len(), 1, "{told:?}");
    assert!(told[0].contains("The person stopped it themselves"));
}

/// Exploratory 12/26: it was moved into a finished part and was done itself a moment later. The part
/// stood there with every subtask finished and no check.
#[tokio::test]
async fn a_part_that_gets_a_task_which_is_soon_done_is_checked_again() {
    let l = Led::new().await;
    let store = &l.h.store;
    let root = store.query(|c| c.task_row(&l.a)).unwrap().parent_id;
    let part = crate::testkit::create(store, json!({"title": "part", "parentId": root})).id;
    let own = crate::testkit::create(store, json!({"title": "own", "parentId": part})).id;
    l.told().await;
    let intent = || store.query(|c| c.task_row(&part)).unwrap().intent;
    set_intent_as(store, "system", &own, TaskIntent::Done);
    l.h.rt.joining.over(&own).await;
    l.told().await;
    assert_eq!(intent(), TaskIntent::Done);

    let version = store.query(|c| c.task_row(&l.a)).unwrap().version;
    let to = json!({"id": l.a, "newParentId": part, "expectVersion": version});
    l.h.ok("task.move", to).await;
    assert_eq!(intent(), TaskIntent::Todo);
    set_intent_as(store, "system", &l.a, TaskIntent::Done);
    l.h.rt.joining.over(&l.a).await;
    l.told().await;
    assert_eq!(intent(), TaskIntent::Done);
}
