//! Starts ready leaves (§13). Subtasks are dispatched, and a top-level task without subtasks once
//! its plan was approved (a one-step draft, ^b c then y y): approving said "run it". A top-level
//! task created approved is a card the person runs. A task is started at most once: one with any
//! earlier worker run (failed, or ended without being marked done) waits for a person or its
//! leader, so a failing task can't loop and a daemon restart can't start it twice. A person
//! reopening a finished task (done → todo) is that person asking for it again (#254).
//!
//! On unless `CAPTAIN_SCHEDULER=0` (off in test mode unless `=1`): off is manual mode.

pub mod finished;
pub mod leader_guide;
pub mod leader_questions;
pub mod leaderless;
mod leaders;
mod queue;
mod split;
mod stalled;
pub mod stuck;
mod unsplit;
pub mod watchdog;
pub mod worker_handover;

use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use captain_core::{RunRole, RunState, TaskNode};
use captain_protocol::CaptainError;
use serde_json::Value;
use tokio::sync::mpsc;

pub use finished::FinishedTasks;
pub use leader_questions::LeaderQuestions;
pub use leaders::Leaders;
pub use watchdog::Watchdog;
pub use worker_handover::WorkerHandover;

use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::runs::service::overtaken;
use crate::events::Committed;
use crate::run_control::StartRunRequest;
use crate::runtime::Runtime;
use crate::store::Store;
use stuck::{clear_start_failure, raise_start_failure};

#[derive(Debug, Clone, Copy)]
pub struct SchedulerConfig {
    pub enabled: bool,
    /// Worker runs busy at once (not idle), counting ones people started by hand.
    pub max_workers: usize,
    /// Wait this long after the last task or run event before dispatching, so a tree built call
    /// by call (task new, task block, …) is complete before its first leaf starts.
    pub settle: Duration,
}

impl SchedulerConfig {
    #[must_use]
    pub fn from(cfg: &crate::config::DaemonConfig) -> Self {
        let test = cfg.test;
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let max_workers = cfg.seconds("CAPTAIN_MAX_WORKERS", 3.0).max(1.0) as usize;
        let settle_ms = cfg.seconds(
            "CAPTAIN_SCHEDULER_SETTLE_MS",
            if test { 300.0 } else { 3000.0 },
        );
        Self {
            enabled: cfg.flag("CAPTAIN_SCHEDULER"),
            max_workers,
            settle: Duration::from_secs_f64(settle_ms / 1000.0),
        }
    }
}

#[derive(Debug, Default)]
struct State {
    /// Tasks that failed to start, at the version they failed at: retried once they change.
    failed: HashMap<String, i64>,
    /// Worker runs of split tasks already decided on (split.rs).
    split_seen: HashSet<String>,
    subs: Vec<Subscription>,
    worker: Option<tokio::task::JoinHandle<()>>,
}

#[derive(Debug)]
pub struct Scheduler {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    leaders: Arc<Leaders>,
    /// Measures a split task's work (split.rs); none in tests that don't need it.
    worktrees: Option<Arc<crate::domains::git::worktrees::Worktrees>>,
    config: SchedulerConfig,
    /// Bumped by every poke: only the newest timer runs a pass.
    pokes: AtomicU64,
    /// Passes never overlap: a poke during one runs another right after.
    passing: tokio::sync::Mutex<()>,
    state: Mutex<State>,
}

/// Worker states that take a slot. An idle worker waits for input and costs nothing; a finished
/// worker sits idle until someone stops it, so counting idle ones would stall the queue for good.
fn busy(s: RunState) -> bool {
    matches!(
        s,
        RunState::Queued | RunState::Starting | RunState::Working | RunState::WaitingPermission
    )
}

/// Critical path first, then earlier batch, then tree order (§13).
fn priority(a: &TaskNode, b: &TaskNode) -> std::cmp::Ordering {
    b.on_critical_path
        .cmp(&a.on_critical_path)
        .then_with(|| a.wave.unwrap_or(i64::MAX).cmp(&b.wave.unwrap_or(i64::MAX)))
        .then_with(|| a.task.ord.total_cmp(&b.task.ord))
        .then_with(|| a.task.id.cmp(&b.task.id))
}

impl Scheduler {
    #[must_use]
    pub fn new(
        rt: Arc<Runtime>,
        store: Arc<Store>,
        leaders: Arc<Leaders>,
        worktrees: Option<Arc<crate::domains::git::worktrees::Worktrees>>,
        config: SchedulerConfig,
    ) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            leaders,
            worktrees,
            config,
            pokes: AtomicU64::new(0),
            passing: tokio::sync::Mutex::new(()),
            state: Mutex::new(State::default()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Schedule a pass after the settle delay; events inside it push it back.
    pub fn poke(self: &Arc<Self>) {
        let n = self.pokes.fetch_add(1, Ordering::Relaxed) + 1;
        let me = Arc::clone(self);
        tokio::spawn(async move {
            tokio::time::sleep(me.config.settle).await;
            if me.pokes.load(Ordering::Relaxed) == n {
                me.pass().await;
                // No event says that a pause is over.
                if let Some(at) = me.rt.run_control().next_start() {
                    tokio::time::sleep_until(at.into()).await;
                    me.poke();
                }
            }
        });
    }

    /// One dispatch pass.
    pub async fn pass(&self) {
        let _one = self.passing.lock().await;
        self.rt.run_control().release_starts();
        if let Err(err) = self.leaders.pass().await {
            tracing::error!(error = %err, "leader pass failed");
        }
        self.settle_splits().await;
        let picked = match self.pick() {
            Ok(p) => p,
            Err(err) => {
                tracing::error!(error = %err, "scheduler could not pick tasks");
                return;
            }
        };
        for task in picked {
            // Starts take their turn, seconds each. What the person cancelled, paused or archived
            // since the pick, the task or one above it, starts no more (exploratory D23).
            match self.still_startable(&task) {
                Ok(true) => self.dispatch(&task).await,
                Ok(false) => tracing::info!(task = task.task.id, "not started: no longer ready"),
                Err(err) => tracing::error!(error = %err, "scheduler could not check a task"),
            }
        }
    }

    fn still_startable(&self, task: &TaskNode) -> Result<bool, CaptainError> {
        self.store.query(|c| {
            let ready = self.startable(c, &c.runs_active()?)?;
            Ok(ready.iter().any(|n| n.task.id == task.task.id))
        })
    }

    /// The tasks a pass would start now, in order.
    pub fn pick(&self) -> Result<Vec<TaskNode>, CaptainError> {
        let rc = self.rt.run_control();
        if rc.start_waits(None) {
            return Ok(Vec::new());
        }
        let most = if rc.starts_one() { 1 } else { usize::MAX };
        let (mut ready, free) = self.store.query(|c| {
            let active = c.runs_active()?;
            let free = self.free_slots(&active);
            let ready = if free == 0 {
                Vec::new()
            } else {
                self.startable(c, &active)?
            };
            Ok::<_, CaptainError>((ready, free))
        })?;
        ready.retain(|n| !rc.start_waits(Some(&n.task.id)));
        ready.sort_by(priority);
        ready.truncate(free.min(most));
        Ok(ready)
    }

    async fn dispatch(&self, task: &TaskNode) {
        let started = async {
            let brief = self.store.query(|c| c.task_brief(&task.task.id))?.brief;
            let (model, effort) =
                crate::domains::tasks::inherit::model_and_effort(&self.store, &task.task)?;
            let model = model.unwrap_or_else(|| self.rt.config.default_model.clone());
            let mut req = StartRunRequest::new(&task.task.id, RunRole::Worker, brief, model);
            req.effort = effort;
            // The person may have chosen them for the start that failed.
            if let Some(run) = self.store.query(|c| unsplit::failed_start(c, task))? {
                req.model = run.model;
                req.effort = run.effort;
            }
            self.rt.run_control().start_run(req, "system").await
        }
        .await;
        match started {
            Ok(run) => {
                tracing::info!(task = task.task.id, run = run.id, "scheduler started a run");
                if let Err(err) = clear_start_failure(&self.store, &task.task.id) {
                    tracing::warn!(task = task.task.id, error = %err, "could not close a start failure");
                }
            }
            // Someone started, cancelled or paused it between the pick and now.
            Err(err) if overtaken(&err) => {
                tracing::info!(task = task.task.id, error = %err, "not started: overtaken");
            }
            Err(err) => {
                // A task that can't start (bad model, git failure) must not block the rest of the
                // queue, nor be retried on every event: it waits for a person, until someone
                // changes it.
                self.lock()
                    .failed
                    .insert(task.task.id.clone(), task.task.version);
                tracing::error!(task = task.task.id, error = %err, "scheduler could not start a task");
                if let Err(ask_err) = raise_start_failure(
                    &self.store,
                    &task.task.id,
                    &task.task.title,
                    &task.task.updated_at,
                    "",
                    &err,
                ) {
                    tracing::error!(error = %ask_err, "scheduler could not raise an ask");
                }
            }
        }
    }
}

/// Events a pass reacts to.
fn relevant(e: &crate::events::PublishedEvent) -> bool {
    // A closed card may be what held a start.
    e.entity == "task"
        || e.entity == "ask"
        || e.json
            .get("type")
            .and_then(Value::as_str)
            .is_some_and(|t| t.starts_with("run."))
}

impl Domain for Scheduler {
    fn name(&self) -> &'static str {
        "scheduler"
    }

    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        if self.config.enabled {
            // The listener runs under the store lock: it hands the batch to a worker that reads
            // the store once the lock is free, in order.
            let (tx, mut rx) = mpsc::unbounded_channel::<(Vec<Arc<Value>>, bool)>();
            let sub = self.rt.bus.on(move |b: &Committed| {
                let poke = b.0.iter().any(relevant);
                let events: Vec<Arc<Value>> = b.0.iter().map(|e| Arc::clone(&e.json)).collect();
                let _ = tx.send((events, poke));
            });
            let me = Arc::clone(&self);
            let worker = tokio::spawn(async move {
                while let Some((events, poke)) = rx.recv().await {
                    if let Err(err) = me.leaders.observe(&events) {
                        tracing::warn!(error = %err, "could not collect leader news");
                    }
                    if poke {
                        me.poke();
                    }
                }
            });
            let mut st = self.lock();
            st.subs.push(sub);
            st.worker = Some(worker);
            drop(st);
            self.poke();
        }
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        let mut st = self.lock();
        st.subs.clear();
        if let Some(w) = st.worker.take() {
            w.abort();
        }
        drop(st);
        // A pending timer finds a newer poke count and does nothing.
        self.pokes.fetch_add(1, Ordering::Relaxed);
        Box::pin(async {})
    }
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;
    use crate::domain::CallOptions;
    use crate::testkit::{Harness, RunCall, settle};
    use captain_core::{AskKind, AskListParams, AskState};
    use serde_json::json;

    fn starts(h: &Harness) -> Vec<StartRunRequest> {
        h.runs
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                RunCall::Start(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    fn sent(h: &Harness) -> Vec<(String, String)> {
        h.runs
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                RunCall::Send(to, t) => Some((to, t)),
                _ => None,
            })
            .collect()
    }

    fn open_asks(h: &Harness, task: &str) -> Vec<captain_core::Ask> {
        h.store
            .query(|c| {
                c.ask_list(&AskListParams {
                    task_id: Some(task.to_owned()),
                    state: Some(AskState::Open),
                    ..AskListParams::default()
                })
            })
            .unwrap()
            .items
    }

    /// An approved plan: a root with two subtasks, the second after the first.
    async fn plan(h: &Harness) -> (String, String, String) {
        let id = |v: serde_json::Value| v["task"]["id"].as_str().unwrap().to_owned();
        let root = id(h
            .ok(
                "task.create",
                json!({"title": "root", "brief": "b", "acceptance": "a", "phase": "draft"}),
            )
            .await);
        let a = id(h
            .ok(
                "task.create",
                json!({"title": "a", "brief": "b", "acceptance": "a", "parentId": root, "phase": "draft"}),
            )
            .await);
        let b = id(h
            .ok(
                "task.create",
                json!({"title": "b", "brief": "b", "acceptance": "a", "parentId": root, "phase": "draft"}),
            )
            .await);
        h.ok("task.addDep", json!({"blockerId": a, "blockedId": b}))
            .await;
        let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
        h.ok("plan.approve", json!({"id": root, "expectVersion": v}))
            .await;
        (root, a, b)
    }

    fn scheduler(h: &Harness, max_workers: usize) -> Arc<Scheduler> {
        Scheduler::new(
            Arc::clone(&h.rt),
            Arc::clone(&h.store),
            Arc::new(Leaders::new(Arc::clone(&h.rt), Arc::clone(&h.store), None)),
            None,
            SchedulerConfig {
                enabled: true,
                max_workers,
                settle: Duration::from_millis(10),
            },
        )
    }

    #[tokio::test]
    async fn a_pass_starts_the_leader_and_the_ready_leaf_once() {
        let h = Harness::new(true).await;
        let (root, a, _) = plan(&h).await;
        let s = scheduler(&h, 3);
        s.pass().await;
        let st = starts(&h);
        assert_eq!(st.len(), 2, "{st:?}");
        assert_eq!(st[0].role, RunRole::Leader);
        assert_eq!(st[0].task_id.as_deref(), Some(root.as_str()));
        assert!(st[0].brief.contains("## You lead this task"));
        assert!(
            st[0]
                .brief
                .contains(&format!("--parent {root} --phase draft"))
        );
        assert_eq!(st[1].role, RunRole::Worker);
        assert_eq!(st[1].task_id.as_deref(), Some(a.as_str()));
        let led = h.store.query(|c| c.task_get(&root)).unwrap().task.task;
        assert!(led.leader_run_id.is_some());
        // Started once: the leaf has a run now, the leader is recorded.
        s.pass().await;
        assert_eq!(starts(&h).len(), 2);
    }

    #[tokio::test]
    async fn no_free_slot_no_start() {
        let h = Harness::new(true).await;
        plan(&h).await;
        let s = scheduler(&h, 1);
        assert_eq!(s.pick().unwrap().len(), 1);
        let other = h.ok("task.create", json!({"title": "by hand"})).await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        h.agent(RunRole::Worker, Some(&other));
        assert!(s.pick().unwrap().is_empty());
    }

    #[tokio::test]
    async fn start_failures_are_told_once_and_block_until_the_task_changes() {
        let h = Harness::new(true).await;
        let (_, a, _) = plan(&h).await;
        let task = h.store.query(|c| c.task_get(&a)).unwrap().task.task;
        let err = CaptainError::new(captain_protocol::ErrorCode::Validation, "no repository")
            .with_hint("capi task set --repo");
        for _ in 0..2 {
            raise_start_failure(&h.store, &a, &task.title, &task.updated_at, "", &err).unwrap();
        }
        let asks = open_asks(&h, &a);
        assert_eq!(asks.len(), 1);
        assert_eq!(
            asks[0].body,
            "Captain could not start \"a\": no repository. Fix: capi task set --repo. Fix it and change the task (or start it by hand); Captain tries again only then, or after a daemon restart."
        );
        assert!(
            scheduler(&h, 3)
                .pick()
                .unwrap()
                .iter()
                .all(|n| n.task.id != a)
        );
        clear_start_failure(&h.store, &a).unwrap();
        assert!(open_asks(&h, &a).is_empty());
    }

    #[tokio::test]
    async fn the_leader_hears_news_and_a_done_tree_goes_to_it_to_verify() {
        let h = Harness::new(true).await;
        let (root, a, b) = plan(&h).await;
        let s = scheduler(&h, 3);
        s.pass().await;
        let leader = h
            .store
            .query(|c| c.task_get(&root))
            .unwrap()
            .task
            .task
            .leader_run_id
            .unwrap();
        for id in [&a, &b] {
            let worker = h.agent(RunRole::Worker, Some(id));
            let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
            h.call_as(
                &worker,
                "task.update",
                json!({"id": id, "expectVersion": v, "patch": {"intent": "done"}}),
                CallOptions::default(),
            )
            .await
            .unwrap();
        }
        let events: Vec<Arc<Value>> = crate::events::EventLog::read(&*h.store, 0)
            .unwrap()
            .into_iter()
            .map(|e| e.json)
            .collect();
        s.leaders.observe(&events).unwrap();
        s.pass().await;
        let to_leader: Vec<String> = sent(&h)
            .into_iter()
            .filter(|(to, _)| *to == leader)
            .map(|(_, t)| t)
            .collect();
        assert_eq!(to_leader.len(), 1, "{to_leader:?}");
        let news = &to_leader[0];
        assert!(
            news.starts_with("[captain] News in your tree \"root\":"),
            "{news}"
        );
        assert!(news.contains("\"a\" is now done."));
        assert!(news.contains("Every subtask is done or cancelled. Check the result against this task's acceptance, then set it to verify."));
        assert!(news.contains(&format!("- {a} \"a\": done")));
        assert!(news.contains("No open asks for you."));
    }

    #[tokio::test]
    async fn a_finished_task_stops_its_worker_and_closes_agent_questions() {
        let h = Harness::new(true).await;
        let (_, a, _) = plan(&h).await;
        let worker = h.agent(RunRole::Worker, Some(&a));
        let wid = worker.run.clone().unwrap().id;
        h.call_as(
            &worker,
            "ask.create",
            json!({"body": "which?", "taskId": a, "routeTo": "user"}),
            CallOptions::default(),
        )
        .await
        .unwrap();
        let v = h.ok("task.get", json!({"id": a})).await["task"]["version"].clone();
        h.ok(
            "task.update",
            json!({"id": a, "expectVersion": v, "patch": {"intent": "done"}}),
        )
        .await;
        for _ in 0..50 {
            settle().await;
            if h.runs.calls().contains(&RunCall::Stop(wid.clone())) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(h.runs.calls().contains(&RunCall::Stop(wid)));
        assert!(open_asks(&h, &a).is_empty());
    }

    /// The run ended as a stop does (`FakeRuns` only records the stop).
    fn stopped(h: &Harness, run: &str) {
        let p: captain_core::domains::runs::TransitionParams =
            serde_json::from_value(json!({"id": run, "to": "killed", "confidence": "certain"}))
                .unwrap();
        h.store
            .command_as("system", |c, ctx| c.run_transition(ctx, &p))
            .unwrap();
    }

    /// #663: stopping runs alone did not hold a tree; blocking its root pauses it, todo resumes.
    #[tokio::test]
    async fn blocking_a_tree_pauses_it_and_todo_resumes_it() {
        let h = Harness::new(true).await;
        let (root, a, _) = plan(&h).await;
        // A second ready leaf waits for the one worker slot: a pause must hold it too.
        let c = h
            .ok(
                "task.create",
                json!({"title": "c", "brief": "b", "acceptance": "a", "parentId": root, "phase": "approved"}),
            )
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let s = scheduler(&h, 1);
        s.pass().await;
        let st = starts(&h);
        assert_eq!(st.len(), 2, "{st:?}");
        let set = |intent: &'static str| {
            let (h, root) = (&h, root.clone());
            async move {
                let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
                h.ok(
                    "task.update",
                    json!({"id": root, "expectVersion": v, "patch": {"intent": intent}}),
                )
                .await;
            }
        };
        set("blocked").await;
        let live: Vec<String> = h
            .store
            .query(captain_core::Core::runs_active)
            .unwrap()
            .into_iter()
            .map(|r| r.run.id)
            .collect();
        for _ in 0..50 {
            settle().await;
            let stops = h
                .runs
                .calls()
                .iter()
                .filter(|c| matches!(c, RunCall::Stop(_)))
                .count();
            if stops >= live.len() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for id in &live {
            assert!(h.runs.calls().contains(&RunCall::Stop(id.clone())), "{id}");
            stopped(&h, id);
        }
        s.pass().await;
        assert_eq!(starts(&h).len(), 2, "paused: nothing starts");
        set("todo").await;
        s.pass().await;
        let st = starts(&h);
        assert_eq!(st.len(), 4, "{st:?}");
        assert_eq!(st[2].role, RunRole::Leader);
        assert!(
            [a.as_str(), c.as_str()].contains(&st[3].task_id.as_deref().unwrap_or_default()),
            "{st:?}"
        );
        s.pass().await;
        assert_eq!(starts(&h).len(), 4, "resumed once");
    }

    /// #663: cancelling a tree's root stops every worker and leader in it, not only its own.
    #[tokio::test]
    async fn cancelling_the_root_stops_every_run_in_its_tree() {
        let h = Harness::new(true).await;
        let (root, _, _) = plan(&h).await;
        scheduler(&h, 2).pass().await;
        let live: Vec<String> = h
            .store
            .query(captain_core::Core::runs_active)
            .unwrap()
            .into_iter()
            .map(|r| r.run.id)
            .collect();
        assert!(live.len() >= 2, "{live:?}");
        let v = h.ok("task.get", json!({"id": root})).await["task"]["version"].clone();
        h.ok(
            "task.update",
            json!({"id": root, "expectVersion": v, "patch": {"intent": "cancelled"}}),
        )
        .await;
        for _ in 0..50 {
            settle().await;
            if live
                .iter()
                .all(|id| h.runs.calls().contains(&RunCall::Stop(id.clone())))
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        for id in &live {
            assert!(h.runs.calls().contains(&RunCall::Stop(id.clone())), "{id}");
        }
    }

    #[tokio::test]
    async fn a_quiet_worker_is_reminded_once_then_reported() {
        let h = Harness::new(true).await;
        let (_, a, _) = plan(&h).await;
        let worker = h.agent(RunRole::Worker, Some(&a)).run.unwrap().id;
        let wh = &h.domains.worker_handover;
        wh.on_turn_ended(&worker, "done, committed").await.unwrap();
        assert!(sent(&h)[0].1.contains("is still todo"));
        wh.on_turn_ended(&worker, "done, committed").await.unwrap();
        let asks = open_asks(&h, &a);
        assert_eq!(asks[0].kind, AskKind::Stuck);
        assert!(asks[0].body.contains("ended its turn twice"));
        wh.on_turn_ended(&worker, "x").await.unwrap();
        assert_eq!(open_asks(&h, &a).len(), 1, "once per run");
    }

    #[tokio::test]
    async fn a_main_task_worker_nobody_spoke_to_is_reminded_then_reported() {
        // Desktop dogfood #594: a 直接跑 task's worker logged its result and stopped for good.
        let h = Harness::new(true).await;
        let task = h
            .ok(
                "task.create",
                json!({"title": "solo", "brief": "b", "acceptance": "a"}),
            )
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let worker = h.agent(RunRole::Worker, Some(&task)).run.unwrap().id;
        let wh = &h.domains.worker_handover;
        wh.on_turn_ended(&worker, "Logged the count.")
            .await
            .unwrap();
        assert!(sent(&h)[0].1.contains("is still todo"));
        wh.on_turn_ended(&worker, "Logged the count.")
            .await
            .unwrap();
        let asks = open_asks(&h, &task);
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].route_to, "user");
    }

    #[tokio::test]
    async fn a_main_task_worker_is_left_alone_until_the_person_denied_it_something() {
        let h = Harness::new(true).await;
        let task = h
            .ok(
                "task.create",
                json!({"title": "solo", "brief": "b", "acceptance": "a"}),
            )
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
        let worker = h.agent(RunRole::Worker, Some(&task)).run.unwrap().id;
        let wh = &h.domains.worker_handover;
        // A conversation in its terminal: quiet turns are normal.
        let said = captain_core::domains::tasks::LogParams {
            id: task.clone(),
            kind: "note".into(),
            text: format!(
                "{} worker {worker} (take-over): what about tests?",
                crate::domains::policies::typed_input::TYPED_MARK
            ),
        };
        h.store
            .command_as("user", |c, ctx| c.task_log(ctx, &said))
            .unwrap();
        wh.on_turn_ended(&worker, "Anything else?").await.unwrap();
        assert!(sent(&h).is_empty());
        let p = captain_core::CreateAskParams {
            options: Vec::new(),
            body: "Write outside the worktree?".into(),
            task_id: Some(task.clone()),
            run_id: Some(worker.clone()),
            kind: Some(AskKind::Permission),
            route_to: Some("user".into()),
            request_id: None,
        };
        let ask = h
            .store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))
            .unwrap()
            .ask
            .id;
        // Decided in the core: the fake agent here has no dialog waiting.
        let d = captain_core::domains::asks::DecideParams {
            id: ask,
            decision: captain_core::domains::asks::Decision::Deny,
            message: Some("not outside".into()),
            scope: None,
        };
        h.store
            .command_as("user", |c, ctx| c.ask_decide(ctx, &d))
            .unwrap();
        // Denied, it logs a note and stops (#251): reminded, then the person is asked.
        wh.on_turn_ended(&worker, "Logged a note.").await.unwrap();
        assert!(sent(&h)[0].1.contains("is still todo"));
        wh.on_turn_ended(&worker, "Logged a note.").await.unwrap();
        let asks = open_asks(&h, &task);
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].kind, AskKind::Stuck);
        assert_eq!(asks[0].route_to, "user");
    }

    #[tokio::test]
    async fn a_leader_ending_on_a_question_files_it_for_the_person() {
        let h = Harness::new(true).await;
        let (root, _, _) = plan(&h).await;
        let leader = h.agent(RunRole::Leader, Some(&root)).run.unwrap().id;
        let lq = &h.domains.leader_questions;
        lq.on_turn_ended(&leader, "All set up.").await.unwrap();
        assert!(open_asks(&h, &root).is_empty());
        lq.on_turn_ended(&leader, "Plan ready.\n\nShould I split the API?")
            .await
            .unwrap();
        let asks = open_asks(&h, &root);
        assert_eq!(asks.len(), 1);
        assert_eq!(asks[0].author, format!("run:{leader}"));
        assert!(asks[0].body.starts_with("The leader of \"root\""));
        lq.on_turn_ended(&leader, "Still: should I split it?")
            .await
            .unwrap();
        assert_eq!(open_asks(&h, &root).len(), 1, "its own open ask is enough");
    }
}
