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
