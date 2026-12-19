//! `events.tail` and `events.wait` (§10.3; TS `server/handlers.ts`): reading the event log, and
//! blocking until a run, an ask or a model trial reaches one of the given states.

use std::sync::Arc;
use std::time::Duration;

use captain_core::{AskState, RunState, TailParams, TrialState};
use captain_protocol::CaptainError;
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

use crate::domain::{Call, Domain, Registry};
use crate::events::Committed;
use crate::runtime::Runtime;
use crate::store::Store;

#[derive(Debug)]
pub struct Events {
    rt: Arc<Runtime>,
    store: Arc<Store>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Condition {
    Run { id: String, states: Vec<RunState> },
    Ask { id: String, states: Vec<AskState> },
    Trial { id: String, states: Vec<TrialState> },
}

#[derive(Debug, Deserialize)]
struct CheckStateParams {}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WaitParams {
    any: Vec<Condition>,
    timeout_ms: Option<u64>,
}

impl Events {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self { rt, store })
    }

    /// The first condition that holds now; a run that ended in another state is
    /// `run_ended_first`.
    fn check(&self, any: &[Condition]) -> Result<Option<Value>, CaptainError> {
        self.store.query(|c| {
            let cursor = c.last_seq()?;
            for (index, cond) in any.iter().enumerate() {
                match cond {
                    Condition::Run { id, states } => {
                        let run = c.run_get(id)?.run;
                        if states.contains(&run.state) {
                            return Ok(Some(json!({"outcome": "met", "index": index, "cursor": cursor})));
                        }
                        if run.state.is_terminal() {
                            return Ok(Some(
                                json!({"outcome": "run_ended_first", "index": index, "cursor": cursor}),
                            ));
                        }
                    }
                    Condition::Ask { id, states } => {
                        if states.contains(&c.ask_get(id)?.ask.state) {
                            return Ok(Some(json!({"outcome": "met", "index": index, "cursor": cursor})));
                        }
                    }
                    // Every trial state change is a core command, so the commit wake-up covers it.
                    Condition::Trial { id, states } => {
                        if states.contains(&c.trial_get(id)?.trial.state) {
                            return Ok(Some(json!({"outcome": "met", "index": index, "cursor": cursor})));
                        }
                    }
                }
            }
            Ok(None)
        })
    }

    async fn wait(&self, p: WaitParams, call: &Call) -> Result<Value, CaptainError> {
        let (tx, mut rx) = mpsc::unbounded_channel::<()>();
        // Subscribed before the first check, so a commit in between is not missed.
        let _sub = self.rt.bus.on(move |_: &Committed| {
            let _ = tx.send(());
        });
        if let Some(r) = self.check(&p.any)? {
            return Ok(r);
        }
        let deadline = tokio::time::sleep(Duration::from_millis(p.timeout_ms.unwrap_or(30_000)));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                () = &mut deadline => break,
                () = call.cancel.cancelled() => break,
                got = rx.recv() => {
                    if got.is_none() {
                        break;
                    }
                    if let Some(r) = self.check(&p.any)? {
                        return Ok(r);
                    }
                }
            }
        }
        let cursor = self.store.query(captain_core::Core::last_seq)?;
        Ok(json!({"outcome": "timeout", "index": null, "cursor": cursor}))
    }
}

impl Domain for Events {
    fn name(&self) -> &'static str {
        "events"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.sync("events.tail", move |p: TailParams, _: &Call| {
            me.store.query(|c| c.events_tail(&p))
        })?;
        let me = Arc::clone(&self);
        reg.method("events.wait", move |p: WaitParams, call: Call| {
            let me = Arc::clone(&me);
            async move { me.wait(p, &call).await }
        })?;
        // Test builds only (§17.5): the black-box invariants check the database after every case,
        // chaos kills included, without opening the file themselves. Here, not in `system`, because
        // it needs the store; it holds the store's lock while it replays the whole log.
        let me = Arc::clone(&self);
        reg.test_only("system.checkState", move |_: CheckStateParams, _: Call| {
            let out = me.store.query(captain_core::Core::check_state);
            async move { out }
        })
    }
}
