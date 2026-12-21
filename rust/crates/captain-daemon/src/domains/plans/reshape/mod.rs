//! Reshape checks, shadow mode (design: tree-optimizer.md, Luke 12/21). While a tree runs, a
//! finished subtask, a merge conflict, a second failed check or a worker far over its budget is a
//! reason to ask whether the rest of the tree should change: split, merge, drop, reorder. Here a
//! read-only plan checker answers, with the running tree and its numbers inline, and leaves its
//! suggestions as `reshape:*` comments on the nodes. Nothing changes the tree and nobody is told:
//! the trial measures whether the suggestions would have been worth acting on before a leader may.
//!
//! Off unless `CAPTAIN_RESHAPE_SHADOW=1`. Checks of one tree are spaced (`CAPTAIN_RESHAPE_GAP_S`,
//! default 600) and capped at three an hour; reasons that come in between wait for the next one.

pub mod brief;
pub mod signals;
pub mod triggers;

#[cfg(test)]
mod domain_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod triggers_tests;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use captain_core::domains::tasks::TaskTreeParams;
use captain_core::{Core, RunRole, TaskNode};
use captain_protocol::{CaptainError, ErrorCode};
use serde_json::Value;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

pub use brief::ReshapeInput;

use self::signals::{OVER, budget_usd, facts, verify_fails};
use self::triggers::{Hint, hint, next_slot, open_root};
use super::check::PlanCheck;
use super::is_live_node;
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::events::Committed;
use crate::run_control::short_id;
use crate::runtime::Runtime;
use crate::store::Store;

/// The label of a reshape suggestion's comment thread: `reshape:<kind>`.
pub const RESHAPE_LABEL: &str = "reshape";

/// Checks of one tree in any hour.
const PER_HOUR: usize = 3;

/// How the task log names a check.
#[must_use]
pub fn what(reshape: bool) -> &'static str {
    if reshape {
        "reshape check"
    } else {
        "plan check"
    }
}

#[derive(Debug, Default)]
struct Tree {
    reasons: Vec<String>,
    started: Vec<i64>,
    waiting: bool,
}

#[derive(Debug, Default)]
struct State {
    trees: HashMap<String, Tree>,
    /// (task, reason kind) already given once: a second failed check or an overrun is news once.
    said: HashSet<(String, &'static str)>,
    sub: Option<Subscription>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Debug)]
pub struct Reshape {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    check: Arc<PlanCheck>,
    enabled: bool,
    model: Option<String>,
    gap_ms: i64,
    state: Mutex<State>,
}

/// What a reshape domain is set to do; from the daemon's config in production.
#[derive(Debug, Clone, Default)]
pub struct Settings {
    pub enabled: bool,
    pub model: Option<String>,
    pub gap_ms: i64,
}

impl Settings {
    #[must_use]
    pub fn from_config(rt: &Runtime) -> Self {
        #[allow(clippy::cast_possible_truncation)]
        let gap_ms = (rt.config.seconds("CAPTAIN_RESHAPE_GAP_S", 600.0) * 1000.0) as i64;
        Self {
            enabled: rt.config.var("CAPTAIN_RESHAPE_SHADOW") == Some("1"),
            model: rt.config.var("CAPTAIN_RESHAPE_MODEL").map(str::to_owned),
            gap_ms,
        }
    }
}

impl Reshape {
    #[must_use]
    pub fn new(
        rt: Arc<Runtime>,
        store: Arc<Store>,
        check: Arc<PlanCheck>,
        settings: Settings,
    ) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            check,
            enabled: settings.enabled,
            model: settings.model,
            gap_ms: settings.gap_ms,
            state: Mutex::new(State::default()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The reason a hint gives, and the task it is about; `None` when it is no reason.
    fn reason(&self, c: &Core, hint: &Hint) -> Result<Option<(String, String)>, CaptainError> {
        let named = |id: &str| -> Result<String, CaptainError> {
            let t = c.task_get(id)?.task.task;
            Ok(format!("Subtask {} \"{}\"", short_id(&t.id), t.title))
        };
        Ok(match hint {
            Hint::Done(t) => Some((t.clone(), format!("{} finished.", named(t)?))),
            Hint::Conflict(t) => Some((
                t.clone(),
                format!("{}'s branch conflicted with its parent's.", named(t)?),
            )),
            Hint::CheckFailed(t) => {
                let n = verify_fails(c, t)?;
                (n >= 2 && self.lock().said.insert((t.clone(), "checks")))
                    .then(|| {
                        Ok::<_, CaptainError>((
                            t.clone(),
                            format!("{} failed its check {n} times.", named(t)?),
                        ))
                    })
                    .transpose()?
            }
            Hint::Run(run_id) => {
                let run = c.run_get(run_id)?.run;
                let Some(t) = run.task_id.filter(|_| run.role == RunRole::Worker) else {
                    return Ok(None);
                };
                let node = c.task_get(&t)?.task;
                let f = facts(c, &node, self.rt.clock.now_ms())?;
                let budget = budget_usd(node.task.size);
                (f.worker_usd > OVER * budget && self.lock().said.insert((t.clone(), "over")))
                    .then(|| {
                        Ok::<_, CaptainError>((
                            t.clone(),
                            format!(
                                "{}'s workers have cost ${:.2}, over {OVER}x its ~${budget:.2} budget.",
                                named(&t)?,
                                f.worker_usd
                            ),
                        ))
                    })
                    .transpose()?
            }
        })
    }

    /// Note the reasons in a batch of events; trees that got one are looked at when they may be.
    fn observe(self: &Arc<Self>, events: &[Arc<Value>]) -> Result<(), CaptainError> {
        let hints: Vec<Hint> = events.iter().filter_map(|e| hint(e)).collect();
        if hints.is_empty() {
            return Ok(());
        }
        let found = self.store.query(|c| {
            let nodes = c.task_nodes()?;
            let mut found = Vec::new();
            for found_hint in &hints {
                if let Some((task, why)) = self.reason(c, found_hint)?
                    && let Some(root) = open_root(&nodes, &task)
                {
                    found.push((root, why));
                }
            }
            Ok(found)
        })?;
        let mut roots = HashSet::new();
        {
            let mut st = self.lock();
            for (root, why) in found {
                st.trees.entry(root.clone()).or_default().reasons.push(why);
                roots.insert(root);
            }
        }
        for root in roots {
            self.wait_then_check(root);
        }
        Ok(())
    }

    /// One waiting check per tree, started at its next slot.
    fn wait_then_check(self: &Arc<Self>, root: String) {
        let wait = {
            let mut st = self.lock();
            let tree = st.trees.entry(root.clone()).or_default();
            if tree.waiting {
                return;
            }
            tree.waiting = true;
            let now = self.rt.clock.now_ms();
            next_slot(&tree.started, now, self.gap_ms, PER_HOUR) - now
        };
        let me = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(u64::try_from(wait).unwrap_or(0))).await;
            me.run_check(&root).await;
        });
    }

    async fn run_check(self: &Arc<Self>, root: &str) {
        let reasons = {
            let mut st = self.lock();
            let tree = st.trees.entry(root.to_owned()).or_default();
            tree.waiting = false;
            std::mem::take(&mut tree.reasons)
        };
        if reasons.is_empty() {
            return;
        }
        let now = self.rt.clock.now_ms();
        let input = self.store.query(|c| {
            let tree = c.task_tree(&TaskTreeParams {
                root_id: Some(root.to_owned()),
                ..TaskTreeParams::default()
            })?;
            let live: Vec<TaskNode> = tree.nodes.into_iter().filter(is_live_node).collect();
            Ok(ReshapeInput {
                reasons: reasons.clone(),
                signals: signals::lines(c, &live, now)?,
            })
        });
        let started = match input {
            Ok(input) => {
                self.check
                    .check_as(root, self.model.clone(), "system", Some(&input))
                    .await
            }
            Err(err) => Err(err),
        };
        match started {
            Ok(_) => {
                let mut st = self.lock();
                st.trees
                    .entry(root.to_owned())
                    .or_default()
                    .started
                    .push(now);
            }
            // A check of this tree is running: these reasons go to the next one.
            Err(err) if err.body.code == ErrorCode::Conflict => {
                let mut st = self.lock();
                let tree = st.trees.entry(root.to_owned()).or_default();
                let mut kept = reasons;
                kept.append(&mut tree.reasons);
                tree.reasons = kept;
                drop(st);
                let me = Arc::clone(self);
                let root = root.to_owned();
                tokio::spawn(async move {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                    me.wait_then_check(root);
                });
            }
            Err(err) => {
                tracing::warn!(task = root, error = %err, "could not start a reshape check");
            }
        }
    }
}

impl Domain for Reshape {
    fn name(&self) -> &'static str {
        "reshape"
    }

    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        if self.enabled {
            // The listener runs under the store lock: the batch is read once the lock is free.
            let (tx, mut rx) = mpsc::unbounded_channel::<Vec<Arc<Value>>>();
            let sub = self.rt.bus.on(move |b: &Committed| {
                let _ = tx.send(b.0.iter().map(|e| Arc::clone(&e.json)).collect());
            });
            let me = Arc::clone(&self);
            let worker = tokio::spawn(async move {
                while let Some(events) = rx.recv().await {
                    if let Err(err) = me.observe(&events) {
                        tracing::warn!(error = %err, "could not look for reshape reasons");
                    }
                }
            });
            let mut st = self.lock();
            st.sub = Some(sub);
            st.worker = Some(worker);
        }
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        let mut st = self.lock();
        st.sub = None;
        if let Some(w) = st.worker.take() {
            w.abort();
        }
        Box::pin(async {})
    }
}
