//! Subscriptions (TECH_DESIGN §14.4–14.5): deterministic routing of source changes. Subscriptions
//! match by code, actions run by code, and an LLM only appears at the end (the agent that is woken).

pub mod answered;
pub mod coalesce;
pub mod matching;
pub mod outbox;
pub mod own_words;
pub mod pr_links;
pub mod service;
pub mod task_prs;
#[cfg(test)]
mod tests;

use std::collections::HashSet;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_adapters::AgentEvent;
use captain_core::AddWatchParams;
use captain_core::domains::tasks::IdParams;
use captain_protocol::CaptainError;
use serde::Deserialize;
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use crate::bus::Subscription;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::sources::service::SourcePolled;
use crate::events::Committed;
use crate::run_control::AgentEventMsg;
use crate::runtime::Runtime;
use pr_links::PrLinks;
use service::{Fired, Observed, Subscriptions, TestParams};

enum Msg {
    /// The seq of the last change of one commit, and its changes.
    Observed(i64, Vec<Observed>),
    Polled,
    /// Tasks changed.
    Tasks,
    PrOpened {
        run_id: String,
        url: String,
    },
}

fn changes_intent(e: &Value) -> bool {
    let intent = |side: &str| e.pointer(&format!("/payload/{side}/intent"));
    e.get("type").and_then(Value::as_str) == Some("task.updated")
        && intent("before") != intent("after")
}

#[derive(Default)]
struct Running {
    subs: Vec<Subscription>,
    tasks: Vec<JoinHandle<()>>,
}

/// `watch.*`, routing of source changes, PR auto-attach and escalation, in one worker so a PR
/// seen for the first time with a problem (a conflict) is attached to its task before the same
/// observation is matched; otherwise only the global ask sees it (12/17).
pub struct SubscriptionsDomain {
    rt: Arc<Runtime>,
    pub service: Arc<Subscriptions>,
    pub links: Arc<PrLinks>,
    escalate_every: Duration,
    running: Mutex<Running>,
}

impl std::fmt::Debug for SubscriptionsDomain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SubscriptionsDomain")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ListParams {
    task_id: Option<String>,
}

impl SubscriptionsDomain {
    #[must_use]
    pub fn new(rt: &Arc<Runtime>, service: Arc<Subscriptions>, links: Arc<PrLinks>) -> Arc<Self> {
        let escalate = service.escalate_ms();
        let every = (escalate / 4).clamp(200, 60_000);
        Arc::new(Self {
            rt: Arc::clone(rt),
            service,
            links,
            escalate_every: Duration::from_millis(u64::try_from(every).unwrap_or(60_000)),
            running: Mutex::new(Running::default()),
        })
    }

    fn route(&self, seq: i64, obs: &[Observed], done: &HashSet<Fired>) {
        if self.service.is_routed(seq) {
            return;
        }
        for o in obs {
            if let Err(err) = self.links.on_observed(o) {
                tracing::warn!(error = %err, "PR auto-attach failed");
            }
        }
        if let Err(err) = self.service.handle(obs, done) {
            tracing::error!(error = %err, "subscription dispatch failed");
        }
        self.service.set_routed(seq);
    }

    /// What the last daemon left. Read by the worker before anything new, which the bus already
    /// queues for it: a change is then in the one or the other, and in order.
    fn catch_up(&self) {
        match self.service.take_over() {
            Ok(left) => {
                for (seq, obs) in &left.batches {
                    self.route(*seq, obs, &left.fired);
                }
            }
            Err(err) => tracing::error!(error = %err, "could not read undelivered source news"),
        }
    }

    fn work(&self, msg: Msg) {
        match msg {
            Msg::Observed(seq, obs) => self.route(seq, &obs, &HashSet::new()),
            Msg::Polled => {
                if let Err(err) = self.service.retire_finished() {
                    tracing::warn!(error = %err, "retiring stale PR asks failed");
                }
            }
            Msg::Tasks => {
                if let Err(err) = self.links.retire_closed() {
                    tracing::warn!(error = %err, "retiring cards about closed PRs failed");
                }
            }
            Msg::PrOpened { run_id, url } => {
                if let Err(err) = self.links.on_opened(&run_id, &url) {
                    tracing::warn!(error = %err, "PR auto-attach failed");
                }
            }
        }
    }
}

impl Domain for SubscriptionsDomain {
    fn name(&self) -> &'static str {
        "subscriptions"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let s = Arc::clone(&self.service);
        reg.sync("watch.add", move |p: AddWatchParams, call: &Call| {
            s.store().command(call, |c, ctx| c.watch_add(ctx, &p))
        })?;
        let s = Arc::clone(&self.service);
        reg.sync("watch.list", move |p: ListParams, _: &Call| {
            let items = s.store().query(|c| c.watch_list(p.task_id.as_deref()))?;
            Ok(serde_json::json!({ "items": items }))
        })?;
        let s = Arc::clone(&self.service);
        reg.sync("watch.remove", move |p: IdParams, call: &Call| {
            s.store().command(call, |c, ctx| c.watch_remove(ctx, &p))
        })?;
        let s = Arc::clone(&self.service);
        reg.sync("watch.test", move |p: TestParams, _: &Call| {
            Ok(serde_json::json!({ "hits": s.test(&p)? }))
        })
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        if let Err(err) = self.service.retire_finished() {
            tracing::warn!(error = %err, "retiring stale PR asks failed");
        }
        if let Err(err) = self.service.begin() {
            tracing::error!(error = %err, "could not read where source news left off");
        }
        // Listeners run under the store lock: they only hand work to the worker.
        let (tx, mut rx) = mpsc::unbounded_channel::<Msg>();
        let bus = &self.rt.bus;
        let t = tx.clone();
        let on_events = bus.on(move |b: &Committed| {
            let (seqs, obs): (Vec<u64>, Vec<Observed>) =
                b.0.iter()
                    .filter_map(|e| Some((e.seq, Observed::of_event(&e.json)?)))
                    .unzip();
            if let Some(seq) = seqs.last().and_then(|s| i64::try_from(*s).ok()) {
                let _ = t.send(Msg::Observed(seq, obs));
            }
            if b.0.iter().any(|e| changes_intent(&e.json)) {
                let _ = t.send(Msg::Tasks);
            }
        });
        let t = tx.clone();
        let on_polled = bus.on(move |_: &SourcePolled| {
            let _ = t.send(Msg::Polled);
        });
        let on_opened = bus.on(move |m: &AgentEventMsg| {
            if let AgentEvent::ToolCall {
                opened_pr: Some(url),
                ..
            } = &m.event
            {
                let _ = tx.send(Msg::PrOpened {
                    run_id: m.run_id.clone(),
                    url: url.clone(),
                });
            }
        });
        let me = Arc::clone(&self);
        let worker = tokio::spawn(async move {
            me.catch_up();
            me.work(Msg::Tasks);
            while let Some(msg) = rx.recv().await {
                me.work(msg);
            }
        });
        let me = Arc::clone(&self);
        let escalator = tokio::spawn(async move {
            loop {
                tokio::time::sleep(me.escalate_every).await;
                me.service.escalate().await;
            }
        });
        let mut r = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        r.subs = vec![on_events, on_polled, on_opened];
        r.tasks = vec![worker, escalator];
        drop(r);
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        let mut r = self.running.lock().unwrap_or_else(PoisonError::into_inner);
        r.subs.clear();
        for t in r.tasks.drain(..) {
            t.abort();
        }
        drop(r);
        self.service.stop();
        Box::pin(async {})
    }
}
