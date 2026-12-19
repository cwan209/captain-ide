//! What the person types into an agent's terminal while they have taken it over goes on the task
//! as a note (dogfood #302). Without it only that one agent heard it: the leader relayed the
//! verifier's "add the second example" that the person had just told the worker to drop, the
//! worker refused the leader, and the leader asked the person what they had said.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use captain_adapters::AgentEvent;
use captain_core::domains::tasks::LogParams;
use captain_core::{Run, RunRole};
use captain_protocol::CaptainError;
use tokio::sync::mpsc;

use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::run_control::{AgentEventMsg, RunChanged};
use crate::runtime::Runtime;
use crate::store::Store;

/// Starts every such note, so the verify brief and the leader can pick them out of the history.
pub const TYPED_MARK: &str = "the person typed in the terminal of";

/// Claude reports a prompt a moment after Enter; a hand-back right after it must not lose it.
const HANDBACK_GRACE_MS: i64 = 5_000;
const MAX_CHARS: usize = 2_000;

#[derive(Debug)]
enum Seen {
    Input(String),
    Changed { taken_over: bool, ended: bool },
}

#[derive(Debug, Default)]
struct State {
    /// Runs seen taken over → when they were handed back (`None` while still taken over).
    handed_back: HashMap<String, Option<i64>>,
    subs: Vec<Subscription>,
}

#[derive(Debug)]
pub struct TypedInputNotes {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    state: Mutex<State>,
}

impl TypedInputNotes {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            state: Mutex::new(State::default()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn on_changed(&self, run_id: &str, taken_over: bool, ended: bool) {
        let now = self.rt.clock.now_ms();
        let mut st = self.lock();
        if ended {
            st.handed_back.remove(run_id);
        } else if taken_over {
            st.handed_back.insert(run_id.to_owned(), None);
        } else if let Some(at) = st.handed_back.get_mut(run_id)
            && at.is_none()
        {
            *at = Some(now);
        }
    }

    fn typed_by_person(&self, run: &Run) -> bool {
        if run.taken_over {
            return true;
        }
        let now = self.rt.clock.now_ms();
        self.lock()
            .handed_back
            .get(&run.id)
            .copied()
            .flatten()
            .is_some_and(|at| now - at <= HANDBACK_GRACE_MS)
    }

    fn on_input(&self, run_id: &str, text: &str) {
        let text = text.trim();
        if text.is_empty() {
            return;
        }
        let Ok(run) = self.store.query(|c| c.run_get(run_id)).map(|r| r.run) else {
            return;
        };
        // Captain's terminal is its chat with the person: that is already the conversation.
        if run.role == RunRole::Captain || !self.typed_by_person(&run) {
            return;
        }
        let Some(task_id) = run.task_id.as_deref() else {
            return;
        };
        let mut said: String = text.chars().take(MAX_CHARS).collect();
        if said.len() < text.len() {
            said.push('…');
        }
        let p = LogParams {
            id: task_id.to_owned(),
            kind: "note".into(),
            text: format!(
                "{TYPED_MARK} {} {} (take-over): {said}",
                run.role.as_str(),
                run.id
            ),
        };
        if let Err(err) = self.store.command_as("user", |c, ctx| c.task_log(ctx, &p)) {
            tracing::warn!(task = task_id, error = %err, "could not note what the person typed");
        }
    }
}

impl Domain for TypedInputNotes {
    fn name(&self) -> &'static str {
        "typed-input-notes"
    }

    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        // One worker in bus order: a hand-back must not overtake the prompt typed before it.
        let (tx, mut rx) = mpsc::unbounded_channel::<(String, Seen)>();
        let tx2 = tx.clone();
        let input = self.rt.bus.on(move |m: &AgentEventMsg| {
            if let AgentEvent::UserInput { text, .. } = &m.event {
                let _ = tx.send((m.run_id.clone(), Seen::Input(text.clone())));
            }
        });
        let changed = self.rt.bus.on(move |RunChanged(run): &RunChanged| {
            let seen = Seen::Changed {
                taken_over: run.taken_over,
                ended: run.state.is_terminal(),
            };
            let _ = tx2.send((run.id.clone(), seen));
        });
        let me = Arc::clone(&self);
        tokio::spawn(async move {
            while let Some((run_id, seen)) = rx.recv().await {
                match seen {
                    Seen::Input(text) => me.on_input(&run_id, &text),
                    Seen::Changed { taken_over, ended } => {
                        me.on_changed(&run_id, taken_over, ended);
                    }
                }
            }
        });
        self.lock().subs = vec![input, changed];
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        let mut st = self.lock();
        st.subs.clear();
        st.handed_back.clear();
        Box::pin(async {})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::{Harness, settle};
    use captain_core::domains::runs::UpdateRunParams;
    use captain_core::domains::tasks::HistoryParams;
    use serde_json::json;

    async fn setup(role: RunRole) -> (Harness, String, Run) {
        let h = Harness::new(true).await;
        let t = h
            .ok("task.create", json!({"title": "t", "brief": "b"}))
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let id = h.agent(role, Some(&t)).run.unwrap().id;
        let run = h.store.query(|c| c.run_get(&id)).unwrap().run;
        (h, t, run)
    }

    fn take_over(h: &Harness, run: &str, on: bool) -> Run {
        let p = UpdateRunParams {
            id: run.to_owned(),
            taken_over: Some(on),
            ..UpdateRunParams::default()
        };
        let rec = h
            .store
            .command_as("user", |c, ctx| c.run_update(ctx, &p))
            .unwrap()
            .run
            .run;
        h.rt.bus.emit(&RunChanged(rec.clone()));
        rec
    }

    async fn typed(h: &Harness, run: &str, text: &str) {
        h.rt.bus.emit(&AgentEventMsg {
            run_id: run.to_owned(),
            ts: h.rt.clock.now_iso(),
            event: AgentEvent::UserInput {
                text: text.to_owned(),
                msg_id: None,
                mid_turn: false,
                origin: None,
            },
        });
        settle().await;
    }

    fn notes(h: &Harness, task: &str) -> Vec<String> {
        h.store
            .query(|c| {
                c.task_history(&HistoryParams {
                    id: task.to_owned(),
                    limit: Some(100),
                    cursor: None,
                })
            })
            .unwrap()
            .items
            .into_iter()
            .filter(|i| i.kind == "task.logged")
            .map(|i| i.text)
            .collect()
    }

    #[tokio::test]
    async fn what_the_person_types_while_taken_over_goes_on_the_task() {
        let (h, t, run) = setup(RunRole::Worker).await;
        typed(&h, &run.id, "before take-over: from Captain").await;
        take_over(&h, &run.id, true);
        typed(&h, &run.id, "docs: one example is enough").await;
        let n = notes(&h, &t);
        assert_eq!(
            n,
            vec![format!(
                "note: {TYPED_MARK} worker {} (take-over): docs: one example is enough",
                run.id
            )]
        );
    }

    #[tokio::test]
    async fn a_prompt_reported_just_after_hand_back_still_counts_and_later_ones_do_not() {
        let (h, t, run) = setup(RunRole::Leader).await;
        take_over(&h, &run.id, true);
        settle().await;
        take_over(&h, &run.id, false);
        settle().await;
        typed(&h, &run.id, "typed right before ^b up").await;
        h.rt.clock.advance(HANDBACK_GRACE_MS + 1);
        typed(&h, &run.id, "a relayed message after hand-back").await;
        let n = notes(&h, &t);
        assert_eq!(n.len(), 1, "{n:?}");
        assert!(n[0].ends_with("typed right before ^b up"), "{n:?}");
    }

    #[tokio::test]
    async fn input_to_a_run_nobody_took_over_is_not_noted() {
        let (h, t, run) = setup(RunRole::Worker).await;
        typed(&h, &run.id, "a message Captain delivered").await;
        assert!(notes(&h, &t).is_empty());
    }
}
