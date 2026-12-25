//! Model trials (TECH_DESIGN §21): one leaf task, N variants (model × effort) from the same frozen
//! brief and base commit, each in its own worktree and branch, each judged by the same verifier.
//!
//! `start` starts them, `runner` follows each variant to its end (work, verify commands, verifier)
//! and records it, `budget` holds the caps and presets. Picking a variant, cleanup, guards and
//! stats are `pick`, `cleanup` and `stats` (line D2).

pub mod baseline;
pub mod budget;
pub mod carry_on;
pub mod cleanup;
pub mod pick;
mod picking;
pub mod runner;
pub mod service;
pub mod start;
pub mod stats;

pub use service::TrialPicks;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use captain_adapters::{AgentEvent, ErrorKind};
use captain_core::RunRole;
use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;
use serde_json::Value;

use crate::bus::Subscription;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::git::Worktrees;
use crate::domains::programs::Programs;
use crate::domains::report::Report;
use crate::domains::tasks::role_models::{chosen, usual};
use crate::domains::verify::in_flight::InFlightFile;
use crate::events::Committed;
use crate::own_lock::{self, OwnGuard};
use crate::run_control::{AgentEventMsg, RunChanged};
use crate::runtime::Runtime;
use crate::store::Store;

/// The branch of variant `k` (1-based) of a trial on `task_id`. Not `quoll/<task>/try-<k>`
/// (§21.2): git can't hold that next to the task's own `quoll/<task>` branch.
#[must_use]
pub fn variant_branch(task_id: &str, k: i64) -> String {
    format!("quoll/{task_id}-try-{k}")
}

/// The highest `k` among these variant branches; 0 when there are none.
pub fn last_try_number<'a>(branches: impl Iterator<Item = &'a String>) -> i64 {
    branches
        .filter_map(|b| b.rsplit_once("-try-")?.1.parse::<i64>().ok())
        .max()
        .unwrap_or(0)
}

/// Variant `k`'s worktree: a direct child of the worktrees directory, like a task's.
#[must_use]
pub fn variant_path(worktrees_dir: &std::path::Path, task_id: &str, k: i64) -> PathBuf {
    worktrees_dir.join(format!("{task_id}-try-{k}"))
}

/// Where one variant is.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Phase {
    /// Its worker runs.
    Working { run: String },
    /// Its work is over; the daemon is classifying it or running the verify commands.
    Collecting { run: String },
    /// The verifier judges it.
    Judging {
        run: String,
        verifier: String,
        commands: captain_core::TrialCommands,
        /// The worktree before the verifier started: a verdict from one that changed it is void.
        before: String,
        verdict: Option<runner::Judged>,
    },
}

/// What the daemon follows of one live variant.
#[derive(Debug, Clone)]
pub(crate) struct Live {
    pub phase: Phase,
    /// Tool calls of its worker: the turns of a headless session, near enough (§21.3 `turns`).
    pub tool_calls: i64,
    /// The adapter reported a `--max-budget-usd` stop.
    pub budget_hit: bool,
    /// Its own question is open: shown as `asked`, not ended.
    pub asked: bool,
    /// What Claude said when an error ended the worker's or the verifier's turn.
    pub error: Option<String>,
    /// Whether its worker's turn is over, the hooks at its end too.
    pub turn: runner::turn_end::Turn,
    /// Whether an error that passes stopped the agent.
    pub pause: runner::pause::Pause,
}

#[derive(Debug, Default)]
pub(crate) struct State {
    /// `(trial, variant)` → what it is doing.
    pub variants: HashMap<(String, i64), Live>,
    /// Worker or verifier run → its variant.
    pub by_run: HashMap<String, (String, i64)>,
    /// Trials being stopped, or stopped: nothing of theirs starts any more.
    pub closing: HashSet<String>,
    pub subs: Vec<Subscription>,
}

#[derive(Debug)]
pub struct Trials {
    pub(crate) rt: Arc<Runtime>,
    pub(crate) store: Arc<Store>,
    pub(crate) worktrees: Arc<Worktrees>,
    pub(crate) worktrees_dir: PathBuf,
    pub(crate) command_timeout: Duration,
    pub(crate) state: Mutex<State>,
    pub(crate) saved: InFlightFile<runner::restart::SavedVariant>,
    /// A leader's trial over its budget cap, waiting for the person's yes (ask id → the start). On
    /// disk: the card outlives the daemon.
    pub(crate) pending: InFlightFile<start::Pending>,
    pub(crate) report: OnceLock<Arc<Report>>,
    /// Held while one variant's `asked` is worked out and written.
    pub(crate) asking: Mutex<()>,
}

impl Trials {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>, worktrees: Arc<Worktrees>) -> Arc<Self> {
        let worktrees_dir = rt.config.worktrees_dir.clone();
        let command_timeout =
            Duration::from_secs_f64(rt.config.seconds("CAPTAIN_VERIFY_TIMEOUT_S", 600.0));
        let saved = InFlightFile::named(&rt.config.home, "trials-in-flight.json");
        let pending = InFlightFile::named(&rt.config.home, "trials-asked.json");
        Arc::new(Self {
            saved,
            pending,
            rt,
            store,
            worktrees,
            worktrees_dir,
            command_timeout,
            state: Mutex::new(State::default()),
            report: OnceLock::new(),
            asking: Mutex::new(()),
        })
    }

    /// Reads what a cut run spent from its session log.
    pub fn plug_report(&self, report: Arc<Report>) {
        let _ = self.report.set(report);
    }

    /// Who judges when the trial names nobody: the person's choice for verifiers.
    pub(crate) fn usual_verifier(&self, found: Programs) -> String {
        let cfg = &self.rt.config;
        chosen(cfg, found, RunRole::Verifier).unwrap_or_else(|| usual(cfg, RunRole::Verifier))
    }

    pub(crate) fn lock(&self) -> OwnGuard<'_, State> {
        own_lock::lock(&self.state)
    }

    fn on_agent_event(self: &Arc<Self>, m: &AgentEventMsg) {
        let (budget, through) = {
            let mut st = self.lock();
            let Some(key) = st.by_run.get(&m.run_id).cloned() else {
                return;
            };
            let Some(live) = st.variants.get_mut(&key) else {
                return;
            };
            if let AgentEvent::Error { kind, message, .. } = &m.event
                && *kind != ErrorKind::Budget
            {
                live.error = Some(message.trim().chars().take(runner::MAX_SAID).collect());
            }
            let works = matches!(&live.phase, Phase::Working { run } if *run == m.run_id);
            live.pause.heard(&m.event, works);
            if !works {
                return;
            }
            let through = live.turn.heard(&m.event);
            let budget = match &m.event {
                AgentEvent::ToolCall { .. } => {
                    live.tool_calls += 1;
                    false
                }
                AgentEvent::Error {
                    kind: ErrorKind::Budget,
                    ..
                } => {
                    live.budget_hit = true;
                    true
                }
                _ => false,
            };
            (budget, through)
        };
        // Claude may sit at its prompt after a budget stop; the variant is over either way.
        if budget {
            self.work_ended(&m.run_id);
        } else if through && let Ok(now) = self.store.query(|c| c.run_get(&m.run_id)) {
            self.on_run_changed(&now.run);
        }
    }

    /// Bus listener, under the store lock: only reads the batch.
    fn answered_pending(&self, batch: &Committed) -> Vec<(String, String)> {
        batch
            .0
            .iter()
            .filter(|e| e.json.get("type").and_then(Value::as_str) == Some("ask.answered"))
            .filter(|e| self.pending.get(&e.entity_id).is_some())
            .filter_map(|e| {
                let actor = e.json.get("actor").and_then(Value::as_str)?;
                let answer = e
                    .json
                    .get("payload")
                    .and_then(|p| p.get("after"))
                    .and_then(|a| a.get("answer"))
                    .and_then(Value::as_str)
                    .unwrap_or_default();
                (actor == "user").then(|| (e.entity_id.clone(), answer.to_owned()))
            })
            .collect()
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TrialRef {
    pub trial_id: String,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListParams {
    pub task_id: Option<String>,
    pub state: Option<captain_core::TrialState>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NoParams {}

impl Domain for Trials {
    fn name(&self) -> &'static str {
        "trials"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.method("trial.start", move |p: start::StartParams, call: Call| {
            let me = Arc::clone(&me);
            async move { me.start_trial(p, &call).await }
        })?;
        let me = Arc::clone(&self);
        reg.method("trial.show", move |p: TrialRef, _: Call| {
            let me = Arc::clone(&me);
            async move { me.show_with_baseline(&p.trial_id).await }
        })?;
        let me = Arc::clone(&self);
        reg.sync("trial.list", move |p: ListParams, _: &Call| me.list(&p))?;
        let me = Arc::clone(&self);
        reg.method("trial.stop", move |p: TrialRef, call: Call| {
            let me = Arc::clone(&me);
            async move { me.stop_trial(&p.trial_id, &call).await }
        })?;
        let me = Arc::clone(&self);
        reg.sync("trial.presets", move |_: NoParams, _: &Call| me.presets())?;
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        self.pending.load();
        let me = Arc::clone(&self);
        let on_run = self
            .rt
            .bus
            .on(move |RunChanged(run): &RunChanged| me.on_run_changed(run));
        let me = Arc::clone(&self);
        let on_event = self
            .rt
            .bus
            .on(move |m: &AgentEventMsg| me.on_agent_event(m));
        let me = Arc::clone(&self);
        let on_commit = self.rt.bus.on(move |b: &Committed| {
            if runner::asking::touches_asks(b) && !me.lock().variants.is_empty() {
                let me = Arc::clone(&me);
                tokio::spawn(async move { me.asks_changed() });
            }
            if runner::cancelled::cancels_a_task(b) {
                tokio::spawn(Arc::clone(&me).stop_cancelled());
            }
            let answered = me.answered_pending(b);
            if !answered.is_empty() {
                let me = Arc::clone(&me);
                tokio::spawn(async move {
                    for (ask, answer) in answered {
                        me.on_pending_answer(&ask, &answer).await;
                    }
                });
            }
        });
        self.lock().subs.extend([on_run, on_event, on_commit]);
        Box::pin(async move {
            // After the runs domain's recovery, which leaves the variants to this one.
            if let Err(err) = self.recover() {
                tracing::error!(error = %err, "could not recover running trials");
            }
            Ok(())
        })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.lock().subs.clear();
        Box::pin(async {})
    }
}

pub(crate) fn not_found(msg: impl Into<String>) -> CaptainError {
    CaptainError::new(ErrorCode::NotFound, msg)
}
