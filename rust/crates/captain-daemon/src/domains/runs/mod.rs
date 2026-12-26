//! The runs domain (§4.6, §6, §7): agent processes, their state, approvals, recovery.

pub mod agent_setup;
mod control;
mod draft;
pub mod fake_agent;
pub mod log_read;
mod params;
pub mod policy;
pub mod reaper;
pub mod reduce;
pub mod service;
pub mod spool;

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use captain_adapters::{Adapter, AgentEvent, Origin, pick};
use captain_core::domains::tasks::SetLeaderParams;
use captain_core::{RunListParams, RunRole, Task, TaskPhase, TaskTreeParams};
use captain_protocol::{CaptainError, ErrorCode, Role};
use serde_json::{Value, json};

pub use service::{
    ANSWER_IN_TERMINAL, InterruptedRun, RESTARTED_AT_TRUST, RecoveryReport, RunNeedsUser, Runs,
    RunsOptions, SandboxEnv, decidable_in_captain, ended_for_restart, task_brief,
};

use params::{
    CostParams, HeartbeatParams, IdParams, KeyframeParams, LogParams, ScreenParams, SendParams,
    SignalParams, StartParams, StopParams, TakeoverParams,
};

use crate::config::DaemonConfig;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::lessons::giving;
use crate::domains::limits::Limiter;
use crate::domains::run_tmp;
use crate::domains::scheduler::took::sized_brief;
use crate::domains::scheduler::{SchedulerConfig, before_reopen};
use crate::domains::tasks::decided::halted_after;
use crate::domains::tasks::input::{check_effort, check_model};
use crate::run_control::{PersonTyped, RunControl, SendOutcome, StartRunRequest, StopOptions};
use crate::runtime::{RunRegistry, Runtime};
use crate::store::Store;
use crate::supervisor::keyframes;
use crate::terminal::TerminalHost;

/// Just under the `PermissionRequest` hook's own timeout (24 h), as in TS: while the hook is open the
/// card can be answered with a click. 5 min sent the card to the terminal while the person was away
/// (Luke 12/21: workers sat for hours behind a "去终端回答" card).
const DEFAULT_APPROVAL_WAIT_S: f64 = 24.0 * 60.0 * 60.0 - 60.0;

impl RunsOptions {
    /// The TS daemon's variables (`config.ts`), so the black-box harness drives both the same way.
    #[must_use]
    pub fn from_config(cfg: &DaemonConfig, host_env: BTreeMap<String, String>) -> Self {
        let user_home = host_env.get("HOME").cloned().unwrap_or_default();
        let sandbox = (cfg.var("CAPTAIN_SANDBOX") != Some("0")).then(|| {
            let mut allowed_domains: Vec<String> =
                captain_adapters::claude_code::sandbox::DEFAULT_ALLOWED_DOMAINS
                    .iter()
                    .map(|d| (*d).to_owned())
                    .collect();
            allowed_domains.extend(
                cfg.var("CAPTAIN_SANDBOX_DOMAINS")
                    .unwrap_or("")
                    .split(',')
                    .map(str::trim)
                    .filter(|d| !d.is_empty())
                    .map(str::to_owned),
            );
            SandboxEnv {
                user_home,
                allowed_domains,
            }
        });
        let fake_agent = cfg
            .test
            .then(|| cfg.var("CAPTAIN_TEST_FAKE_AGENT"))
            .flatten()
            .map(|entry| {
                let node = host_env
                    .get("CAPTAIN_TEST_NODE")
                    .cloned()
                    .unwrap_or_else(|| "node".to_owned());
                (entry.to_owned(), node)
            });
        // `capi daemon run` is the daemon: an agent's `capi` is this very binary.
        let cap_path = cfg
            .var("CAPTAIN_CAP_PATH")
            .filter(|p| !p.is_empty())
            .map(str::to_owned)
            .or_else(|| {
                std::env::current_exe()
                    .ok()
                    .map(|p| p.display().to_string())
            })
            .unwrap_or_else(|| "capi".to_owned());
        let keyframe_every = match cfg.var("CAPTAIN_KEYFRAME_EVERY_MIN") {
            Some("off") => Some(Duration::ZERO),
            Some(_) => Some(Duration::from_secs_f64(
                cfg.seconds("CAPTAIN_KEYFRAME_EVERY_MIN", 5.0) * 60.0,
            )),
            // The environment wins; else config.json, as TS `keyframeEveryMsFrom`. Read once at
            // start: the supervisor's tick is fixed for the daemon's life.
            None => super::workspace_config::load(&cfg.home)
                .terminal
                .keyframe_every_min
                .map(|m| Duration::from_secs_f64(m * 60.0)),
        };
        Self {
            home: cfg.home.clone(),
            socket_path: cfg.socket_path.clone(),
            runs_dir: cfg.runs_dir.clone(),
            tmp_root: run_tmp::root(&cfg.home, cfg.test),
            spool_dir: cfg.spool_dir.clone(),
            worktrees_dir: cfg.worktrees_dir.clone(),
            backups_dir: cfg.backups_dir.clone(),
            cap_path,
            agent_paths: pick::all()
                .into_keys()
                .filter_map(|id| {
                    let path = cfg.var(pick::path_variable(&id))?.to_owned();
                    Some((id, path))
                })
                .collect(),
            // The fake agent ignores Claude's settings; a sandbox block there would only mislead.
            sandbox: if fake_agent.is_some() { None } else { sandbox },
            host_env,
            default_model: cfg.default_model.clone(),
            probe_delay: Duration::from_millis(300),
            start_gate: Duration::from_secs(15),
            start_settle: Duration::from_secs(1),
            approval_wait: Duration::from_secs_f64(
                cfg.seconds("CAPTAIN_APPROVAL_WAIT_S", DEFAULT_APPROVAL_WAIT_S),
            ),
            reaper: reaper::DEFAULT_REAPER_LIMITS,
            resume_grace_ms: 30_000,
            resume_again: cfg
                .test_ms("CAPTAIN_TEST_RESUME_AGAIN_MS")
                .map(Duration::from_millis),
            news_settle: SchedulerConfig::from(cfg).settle,
            grace: Duration::from_secs(5),
            keyframe_every,
            fake_agent,
            safe_mode: false,
            scheduled: SchedulerConfig::from(cfg).enabled,
            start_again: cfg
                .test_ms("CAPTAIN_TEST_START_AGAIN_MS")
                .map(Duration::from_millis),
        }
    }
}

/// The adapters Quoll ships.
#[must_use]
pub fn default_adapters() -> HashMap<String, Arc<dyn Adapter>> {
    pick::all().into_iter().collect()
}

/// The domain: `run.*` methods, the reaper, startup reconciliation.
pub struct RunsDomain {
    pub runs: Arc<Runs>,
    store: Arc<Store>,
    limits: Option<Arc<Limiter>>,
    /// Cleanup jobs a crash left pending run once recovery is done (§5.9 step 3).
    tasks: Option<Arc<crate::domains::tasks::Tasks>>,
    reaper: Mutex<Option<tokio::task::JoinHandle<()>>>,
    /// Plugged by the Captain domain once it is built.
    captain: std::sync::OnceLock<Arc<dyn crate::run_control::CaptainInbox>>,
}

impl std::fmt::Debug for RunsDomain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunsDomain").finish_non_exhaustive()
    }
}

impl RunsDomain {
    /// Builds the service and plugs it into the runtime: run control for the task domains, run
    /// tokens for the socket, terminals for attach.
    pub fn build(
        rt: &Arc<Runtime>,
        store: &Arc<Store>,
        tasks: Option<&crate::domains::wiring::TaskDomains>,
        backend: Arc<dyn crate::supervisor::Backend>,
        opts: RunsOptions,
    ) -> Result<Arc<Self>, CaptainError> {
        let problems: std::collections::BTreeSet<String> =
            agent_setup::AgentConfig::load(&opts.home)
                .errors
                .into_iter()
                .chain(super::workspace_config::load(&opts.home).errors)
                .collect();
        for e in problems {
            tracing::warn!(
                error = e,
                "config.json has problems; those sections are ignored"
            );
        }
        let runs = Runs::new(
            Arc::clone(rt),
            Arc::clone(store),
            tasks.map(|t| Arc::clone(&t.worktrees)),
            default_adapters(),
            backend,
            opts,
        );
        let me = Arc::new(Self {
            runs,
            store: Arc::clone(store),
            limits: tasks.map(|t| Arc::clone(&t.limits)),
            tasks: tasks.map(|t| Arc::clone(&t.tasks)),
            reaper: Mutex::new(None),
            captain: std::sync::OnceLock::new(),
        });
        rt.plug_run_control(Arc::clone(&me) as Arc<dyn RunControl>)?;
        rt.plug_runs(Arc::clone(&me) as Arc<dyn RunRegistry>)?;
        rt.plug_terminals(Arc::clone(&me) as Arc<dyn TerminalHost>)?;
        Ok(me)
    }

    /// Where `relay_to_captain` and `notify_captain` go from now on.
    pub fn plug_captain(&self, inbox: Arc<dyn crate::run_control::CaptainInbox>) {
        let _ = self.runs.captain.set(Arc::clone(&inbox));
        let _ = self.captain.set(inbox);
    }

    fn start_reaper(self: &Arc<Self>) {
        let runs = Arc::clone(&self.runs);
        let rt_shutdown = self.runs_rt_shutdown();
        let mut advanced = self.runs_clock_advanced();
        let handle = tokio::spawn(async move {
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            tick.tick().await;
            loop {
                tokio::select! {
                    () = rt_shutdown.cancelled() => break,
                    _ = tick.tick() => {}
                    // The test clock's advance also runs a round.
                    r = advanced.changed() => if r.is_err() { break },
                }
                runs.reap();
                runs.sweep_tmp();
            }
        });
        *self.reaper.lock().unwrap_or_else(PoisonError::into_inner) = Some(handle);
    }

    fn runs_rt_shutdown(&self) -> tokio_util::sync::CancellationToken {
        self.store_rt().shutdown.clone()
    }

    fn runs_clock_advanced(&self) -> tokio::sync::watch::Receiver<i64> {
        self.store_rt().clock.advanced()
    }

    fn store_rt(&self) -> &Arc<Runtime> {
        self.runs.rt()
    }

    /// Who works on `task` when the caller names no role: a top-level task with subtasks has a
    /// leader. A worker started there did the tree's work again until the scheduler replaced it:
    /// its question closed with it, and its uncommitted file was in the way of a subtask's merge
    /// (real Claude, 12/23).
    fn role_for(&self, task: &Task) -> Result<RunRole, CaptainError> {
        if task.parent_id.is_some() {
            return Ok(RunRole::Worker);
        }
        let tree = self.store.query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: Some(task.id.clone()),
                ..TaskTreeParams::default()
            })
        })?;
        let split = tree.nodes.iter().any(|n| n.task.id != task.id);
        Ok(if split {
            RunRole::Leader
        } else {
            RunRole::Worker
        })
    }

    async fn run_start(&self, p: StartParams, call: &Call) -> Result<Value, CaptainError> {
        if call.opts.dry_run {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                "run.start has no dry run: it starts a process",
            ));
        }
        let task = self.store.query(|c| c.task_get(&p.task_id))?.task.task;
        p.model.as_deref().map_or(Ok(()), check_model)?;
        p.effort.as_deref().map_or(Ok(()), check_effort)?;
        let role = match p.role {
            Some(role) => role,
            None => self.role_for(&task)?,
        };
        draft::may_start(&self.store, &task, role, call.caller.kind)?;
        // Before any work and before it counts against a limit; checked again when the row is made.
        // A leader or verifier may join a worker.
        self.store
            .query(|c| c.check_role_free(&task.id, role, true))?;
        if let Some(l) = &self.limits {
            l.spawn(&call.caller)?;
        }
        // Asked for without words or a model of its own, a task that is open again goes back to its
        // agent, as when the scheduler starts it (`reopened.rs`).
        let plain = p.brief.is_none() && p.model.is_none() && p.effort.is_none();
        let before = if plain && task.phase == TaskPhase::Approved {
            self.store.query(|c| before_reopen(c, &task.id, role))?
        } else {
            None
        };
        // An agent may act on what it read before the person cancelled or paused the task, or a part
        // above it: its worker did the work, which was checked and merged into the cancelled part
        // (exploratory C34, 12/25). For the person and Quoll only what comes from now on counts.
        let since = if call.caller.run.is_some() && call.caller.kind != Role::Captain {
            String::new()
        } else {
            self.runs.rt().clock.now_iso()
        };
        let brief = match p.brief {
            Some(b) => b,
            None => giving::hand(self.runs.rt(), &self.store, &task.id, role).await?,
        };
        // A model picks the lessons in it, for seconds. An agent on a task cancelled meanwhile did it
        // and handed it over, and it was open again (exploratory TQ97, 12/24).
        if self.store.query(|c| halted_after(c, &task.id, &since))? {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                format!(
                    "{} was cancelled or paused, or a task above it: no agent was started",
                    task.id
                ),
            )
            .with_hint("leave it, unless the person asks for this work again"));
        }
        // A leader started by hand gets the job a scheduled one gets; on a draft top-level task
        // that job is writing its plan first (Luke 12/21: the tree's leader plans, not Captain).
        let top = role == RunRole::Leader && task.parent_id.is_none();
        let brief = if top {
            sized_brief(
                self.runs.rt(),
                &self.store,
                &brief,
                &task.id,
                task.phase == TaskPhase::Draft,
            )
        } else {
            brief
        };
        let (tree_model, tree_effort) = crate::domains::tasks::inherit::model_and_effort(
            self.runs.rt(),
            &self.store,
            &task,
            role,
        )
        .await?;
        let effort = p.effort.or(tree_effort);
        let model = p
            .model
            .or(tree_model)
            .unwrap_or_else(|| self.runs.opts.default_model.clone());
        let mut req = StartRunRequest::new(&task.id, role, brief, model);
        req.effort = effort;
        let run = match before {
            Some(prev) => self.runs.take_up_again(&prev.id, req).await?,
            None => self.runs.start_run(req, &call.caller.actor).await?,
        };
        if top {
            // Recorded now, so the task page shows its terminal while it plans.
            let p = SetLeaderParams {
                id: task.id.clone(),
                run_id: run.id.clone(),
            };
            if let Err(err) = self
                .store
                .command_as("system", |c, ctx| c.task_set_leader(ctx, &p))
            {
                tracing::warn!(task = task.id, error = %err, "could not record a leader started by hand");
            }
        }
        Ok(json!({ "run": run }))
    }

    async fn run_signal(&self, p: SignalParams, call: &Call) -> Result<Value, CaptainError> {
        let Some(run) = &call.caller.run else {
            return Err(forbidden("run.signal is for agent runs only"));
        };
        let unasked = self.runs.allow_unasked(&run.id, &p.event, &p.payload);
        if let Some(reply) = unasked.await {
            return Ok(json!({ "reply": reply }));
        }
        if let Some(reply) = self.runs.hold_post(&run.id, &p.event, &p.payload).await {
            return Ok(json!({ "reply": reply }));
        }
        let exact = self.runs.exact_call(&run.id, &p.event, &p.payload);
        let events = self
            .runs
            .ingest_hook(&run.id, &p.event, p.payload, Some(p.at));
        if let Some(reply) = self.runs.not_the_persons(&run.id, &events) {
            return Ok(json!({ "reply": reply }));
        }
        if let (Some(words), Some(captain)) = (
            self.runs.persons_words(&run.id, &events),
            self.captain.get(),
        ) && let Some(note) = captain.beside(&run.id, words).await
            && let Some(reply) = self.runs.prompt_note(&run.id, &note)
        {
            return Ok(json!({ "reply": reply }));
        }
        if let Some(reply) = self.runs.said_during_check(&run.id, &events) {
            return Ok(json!({ "reply": reply }));
        }
        // A permission request waits here for the person's decision; its hook prints the reply.
        let Some(request_id) = events.iter().find_map(|e| match e {
            AgentEvent::NeedsApproval { request_id, .. } => Some(request_id.clone()),
            _ => None,
        }) else {
            return Ok(json!({}));
        };
        let reply = self
            .runs
            .await_approval(&run.id, &request_id, exact, call.cancel.clone())
            .await;
        Ok(reply.map_or_else(|| json!({}), |r| json!({ "reply": r })))
    }
}

fn forbidden(msg: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Forbidden, msg)
}

macro_rules! async_handler {
    ($reg:expr, $me:expr, $method:literal, |$m:ident, $p:ident : $pt:ty, $call:ident| $body:expr) => {{
        let outer = Arc::clone(&$me);
        $reg.method($method, move |$p: $pt, $call: Call| {
            let $m = Arc::clone(&outer);
            async move { $body }
        })?;
    }};
}

impl RunsDomain {
    /// From the person (`Origin::User`) or Captain. `words`: what was said, without what the daemon
    /// wrote around it.
    async fn write(
        &self,
        id: &str,
        text: &str,
        words: &str,
        origin: Origin,
    ) -> Result<SendOutcome, CaptainError> {
        let person = origin == Origin::User;
        // First of all: Quoll's old run has ended by now, and the words would go to the new one.
        let again = self.runs.sent_before(id, text, origin);
        // After a restart the app names Captain's old run until it has heard of the new one: the
        // words were refused with "this agent has ended" (a day with real Claude, 12/24).
        if person
            && !again
            && let Some(captain) = self.captain.get()
            && let run = self.runs.get(id)?
            && run.role == RunRole::Captain
            && run.state.is_terminal()
        {
            return captain.send(text).await;
        }
        let request = !person && self.runs.reopens(id);
        let (outcome, run_id) = if again {
            (SendOutcome::Delivered, id.to_owned())
        } else {
            self.runs.send_or_resume(id, text, origin).await?
        };
        // Without words nobody asked for anything: the agent only goes on.
        if request && !words.is_empty() {
            self.runs.note_request(&run_id, words);
        }
        // Dogfood #302/#343: noted on the task, and a check of the task stops.
        if person {
            self.store_rt().bus.emit(&PersonTyped {
                run_id,
                text: words.to_owned(),
                sent: true,
            });
        }
        Ok(outcome)
    }
}

impl Domain for RunsDomain {
    fn name(&self) -> &'static str {
        "runs"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        async_handler!(reg, self, "run.start", |me, p: StartParams, call| me
            .run_start(p, &call)
            .await);
        async_handler!(reg, self, "run.signal", |me, p: SignalParams, call| me
            .run_signal(p, &call)
            .await);
        let me = Arc::clone(&self);
        reg.sync("run.heartbeat", move |p: HeartbeatParams, call: &Call| {
            let Some(run) = &call.caller.run else {
                return Err(forbidden("run.heartbeat is for agent runs only"));
            };
            me.runs.heartbeat(&run.id, p.note.as_deref());
            Ok(json!({}))
        })?;
        async_handler!(reg, self, "run.send", |me, p: SendParams, call| {
            let origin = if call.caller.kind == Role::User {
                Origin::User
            } else {
                Origin::Agent
            };
            // The person and Captain can write to a run that ended: its session is resumed.
            let outcome = if matches!(call.caller.kind, Role::User | Role::Captain) {
                let outcome = me.write(&p.id, &p.text, &p.text, origin).await?;
                if call.caller.kind == Role::Captain
                    && let (Some(captain), Some(task)) =
                        (me.captain.get(), me.runs.get(&p.id)?.task_id)
                {
                    captain.passed_on(&task);
                }
                outcome
            } else if me.runs.sent_before(&p.id, &p.text, origin) {
                SendOutcome::Delivered
            } else {
                me.runs.send_with_tools(&p.id, &p.text, origin).await?
            };
            Ok::<_, CaptainError>(json!({ "outcome": outcome }))
        });
        async_handler!(reg, self, "run.stop", |me, p: StopParams, call| {
            if call.caller.actor == "user" {
                me.runs.note_stopped_by_person(&p.id);
            }
            let opts = StopOptions {
                force: p.force.unwrap_or(false),
                finished: false,
            };
            let run = me.runs.stop_run(&p.id, opts).await?;
            Ok::<_, CaptainError>(json!({ "run": run }))
        });
        let me = Arc::clone(&self);
        reg.sync("run.takeover", move |p: TakeoverParams, call: &Call| {
            Ok(json!({ "run": me.runs.takeover(&p.id, p.on, &call.caller.actor)? }))
        })?;
        let me = Arc::clone(&self);
        reg.sync("run.get", move |p: IdParams, _: &Call| {
            Ok(json!({ "run": me.runs.get(&p.id)? }))
        })?;
        let me = Arc::clone(&self);
        reg.sync("run.list", move |p: RunListParams, _: &Call| {
            me.runs.list(&p)
        })?;
        let me = Arc::clone(&self);
        reg.sync("run.cost", move |p: CostParams, _: &Call| {
            me.store.query(|c| c.run_cost(p.task_id.as_deref()))
        })?;
        let me = Arc::clone(&self);
        reg.sync("run.screen", move |p: ScreenParams, _: &Call| {
            me.runs.screen(&p.id, p.lines.unwrap_or(60))
        })?;
        let me = Arc::clone(&self);
        reg.sync("run.log", move |p: LogParams, _: &Call| {
            log_read::read_log_chunk(
                &me.runs.log_path(&p.id)?,
                p.offset.unwrap_or(0),
                p.limit.unwrap_or(log_read::DEFAULT_LIMIT),
            )
        })?;
        let me = Arc::clone(&self);
        reg.sync("run.keyframes", move |p: IdParams, _: &Call| {
            let dir = keyframes::keyframe_dir_of(&me.runs.log_path(&p.id)?);
            let list = keyframes::list_keyframes(&dir).unwrap_or_default();
            let items: Vec<Value> = list
                .into_iter()
                .map(|k| {
                    json!({ "offset": k.offset, "cols": k.cols, "rows": k.rows, "takenAt": k.taken_at })
                })
                .collect();
            Ok(json!({ "keyframes": items }))
        })?;
        let me = Arc::clone(&self);
        reg.sync("run.keyframe", move |p: KeyframeParams, _: &Call| {
            let dir = keyframes::keyframe_dir_of(&me.runs.log_path(&p.id)?);
            let k = keyframes::read_keyframe(&dir, p.at).ok().flatten();
            Ok(json!({ "keyframe": k.map(|k| json!({
                "offset": k.offset, "cols": k.cols, "rows": k.rows, "takenAt": k.taken_at, "data": k.data,
            })) }))
        })
    }

    /// Spooled hooks, orphans and interrupted runs (§7.2 step 4), then the reaper unless the
    /// daemon is in safe mode.
    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        Box::pin(async move {
            self.runs.reconcile().await;
            if let Some(t) = &self.tasks
                && let Err(e) = t.run_pending_cleanups().await
            {
                tracing::warn!(error = %e, "pending cleanups failed");
            }
            if !self.runs.opts.safe_mode {
                self.start_reaper();
            }
            Ok(())
        })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        Box::pin(async move {
            if let Some(h) = self
                .reaper
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
            {
                h.abort();
            }
            self.runs.stop_for_shutdown().await;
        })
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    fn keyframe_every(home: &std::path::Path, env: Option<&str>) -> Option<Duration> {
        let mut vars = vec![
            ("CAPTAIN_HOME".to_owned(), home.display().to_string()),
            ("CAPTAIN_TEST".to_owned(), "1".to_owned()),
        ];
        if let Some(v) = env {
            vars.push(("CAPTAIN_KEYFRAME_EVERY_MIN".to_owned(), v.to_owned()));
        }
        let cfg = DaemonConfig::from_vars(vars, std::path::Path::new("/")).unwrap();
        RunsOptions::from_config(&cfg, BTreeMap::new()).keyframe_every
    }

    #[test]
    fn keyframe_interval_from_env_then_config_json() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(keyframe_every(d.path(), None), None);
        std::fs::write(
            d.path().join("config.json"),
            r#"{"terminal": {"keyframeEveryMin": 2}}"#,
        )
        .unwrap();
        assert_eq!(
            keyframe_every(d.path(), None),
            Some(Duration::from_secs(120))
        );
        assert_eq!(
            keyframe_every(d.path(), Some("1")),
            Some(Duration::from_secs(60))
        );
        assert_eq!(keyframe_every(d.path(), Some("off")), Some(Duration::ZERO));
        std::fs::write(
            d.path().join("config.json"),
            r#"{"terminal": {"keyframeEveryMin": 0}}"#,
        )
        .unwrap();
        assert_eq!(keyframe_every(d.path(), None), Some(Duration::ZERO));
    }
}
