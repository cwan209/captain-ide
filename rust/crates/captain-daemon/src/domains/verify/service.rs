//! task.verify (§12, §13): the workspace's verify commands first, in the task's worktree; only if
//! they pass does a headless verifier agent judge the acceptance criteria and record a verdict.
//! PASS finishes the task (its worker is stopped by the finished-tasks job); anything else goes
//! back to the worker and to whoever answers for the task (its leader, else the person) as a
//! `verify_fail` ask.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use captain_adapters::{Origin, PermissionMode, RunPolicy};
use captain_core::domains::asks::DismissParams;
use captain_core::domains::runs::RunListParams;
use captain_core::domains::tasks::{HistoryParams, TaskPatch, UpdateParams};
use captain_core::domains::verdicts::RecordVerdictParams;
use captain_core::{
    AskKind, AskListParams, AskState, CreateAskParams, Run, RunRole, RunState, Task, TaskIntent,
    Verdict, VerdictResult, VerdictStage,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod rework;

use super::in_flight::{InFlightFile, Saved};
use super::language::language_section;
use super::shell::{CommandResult, Jail, JailPaths, shell_command, tmp_dirs};
use super::verifier_model;
use crate::bus::Subscription;
use crate::domain::{BoxFuture, Call, Domain, Registry};
use crate::domains::asks::Asks;
use crate::domains::git::Worktrees;
use crate::domains::git::worktrees::TaskPlace;
use crate::domains::policies::typed_input::TYPED_MARK;
use crate::domains::workspace_config;
use crate::events::Committed;
use crate::run_control::{RunChanged, StartRunRequest, StopOptions, short_id};
use crate::runtime::Runtime;
use crate::store::Store;

/// Failed verifier checks on one task before its next failure goes to the person, not the leader.
pub const MAX_FAILED_CHECKS: usize = 3;

/// A verifier reads, runs and judges; it never edits (§10.4, §13). No edit tools exist. Bash runs
/// in the sandbox without asking (it has to run the program to judge it), except a short list of
/// dangerous commands, and is never retried outside it. A panel that records nothing is retried
/// once. Its worktree stays writable (test runs write caches and builds); that it changed nothing
/// is checked by the daemon, not trusted: a verdict from a verifier whose worktree changed is void.
#[must_use]
pub fn verifier_policy() -> RunPolicy {
    RunPolicy {
        allowed_tools: Some(["Bash", "Read", "Grep", "Glob"].map(String::from).to_vec()),
        // Nothing asks: a person approving a verifier's commands one by one defeats it (Mac mini
        // round 2: 3 of 4 verifiers asked, each for a command with `$?`).
        permission_mode: Some(PermissionMode::DontAsk),
        no_user_mcp: Some(true),
        ..RunPolicy::default()
    }
}

/// `--verifiers haiku,sonnet` or repeated flags; else the one model asked for, else the default.
pub fn verifier_models(
    model: Option<&str>,
    verifiers: Option<&[String]>,
    fallback: &str,
) -> Result<Vec<String>, CaptainError> {
    let listed: Vec<String> = verifiers
        .unwrap_or_default()
        .iter()
        .flat_map(|v| v.split(','))
        .map(str::trim)
        .filter(|v| !v.is_empty())
        .map(str::to_owned)
        .collect();
    if !listed.is_empty() && model.is_some() {
        return Err(CaptainError::new(
            ErrorCode::Validation,
            "give either --model or --verifiers, not both",
        ));
    }
    Ok(if listed.is_empty() {
        vec![model.unwrap_or(fallback).to_owned()]
    } else {
        listed
    })
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct VerifyParams {
    pub id: String,
    pub model: Option<String>,
    pub verifiers: Option<Vec<String>>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecordParams {
    pub result: VerdictResult,
    pub passed: Option<i64>,
    pub total: Option<i64>,
    pub summary: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct VerifyOut {
    pub verdict: Option<Verdict>,
    pub verifier_run_id: Option<String>,
    pub verifier_run_ids: Vec<String>,
}

/// The verifiers of one verification and what each has said so far.
#[derive(Debug, Clone)]
struct Panel {
    /// Tells two panels of one task apart (a retry replaces the first).
    id: u64,
    runs: Vec<String>,
    verdicts: HashMap<String, Verdict>,
    /// Verifiers that ended their turn without a verdict.
    silent: HashSet<String>,
    /// What started them, to start them again once if they all go quiet.
    models: Vec<String>,
    brief: String,
    /// The worktree's HEAD and status when they started: a verifier must leave it as it was.
    before: String,
    retried: bool,
    /// When the check began: a person's words to the worker shortly before it (#392) mean the
    /// worker may still be acting on them.
    started: Instant,
    /// Still starting the rest of the panel. Starts wait on each other (the start gate), so a fast
    /// verifier can answer before its peer exists; judging then would count one verdict as the
    /// panel's.
    starting: bool,
}

impl Panel {
    fn answered(&self) -> bool {
        self.verdicts.len() + self.silent.len() >= self.runs.len()
    }
}

#[derive(Debug, Clone)]
enum Flight {
    Commands,
    Panel(Box<Panel>),
}

#[derive(Debug, Default)]
struct State {
    in_flight: HashMap<String, Flight>,
    /// Leaders told of a person's answer: the tasks to check again when their turn ends.
    after_turn_of: HashMap<String, Vec<String>>,
    /// When the person last spoke to each task's worker (#392).
    spoke: HashMap<String, Instant>,
    subs: Vec<Subscription>,
}

/// What a committed batch asks of verification, picked under the store lock.
#[derive(Debug)]
enum Seen {
    Verdict(Verdict),
    LeaderAnswer(String),
    PersonAnswer(String),
    HandedOver(String),
}

#[derive(Debug)]
pub struct Verify {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    worktrees: Arc<Worktrees>,
    asks: Arc<Asks>,
    auto: bool,
    timeout: Duration,
    model: String,
    next_panel: AtomicU64,
    state: Mutex<State>,
    trials: OnceLock<Arc<crate::domains::trials::Trials>>,
    saved: InFlightFile,
}

impl Verify {
    #[must_use]
    pub fn new(
        rt: Arc<Runtime>,
        store: Arc<Store>,
        worktrees: Arc<Worktrees>,
        asks: Arc<Asks>,
    ) -> Arc<Self> {
        let auto = rt.config.flag("CAPTAIN_AUTO_VERIFY");
        let timeout = Duration::from_secs_f64(rt.config.seconds("CAPTAIN_VERIFY_TIMEOUT_S", 600.0));
        let model = verifier_model(&rt.config);
        let saved = InFlightFile::new(&rt.config.home);
        Arc::new(Self {
            rt,
            store,
            worktrees,
            asks,
            auto,
            timeout,
            model,
            next_panel: AtomicU64::new(1),
            state: Mutex::new(State::default()),
            trials: OnceLock::new(),
            saved,
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Verification starts on its own when an agent hands a task over (`CAPTAIN_AUTO_VERIFY`).
    #[must_use]
    pub const fn auto(&self) -> bool {
        self.auto
    }

    pub async fn verify(
        self: &Arc<Self>,
        id: &str,
        model: Option<&str>,
        verifiers: Option<&[String]>,
    ) -> Result<VerifyOut, CaptainError> {
        let task = self.store.query(|c| c.task_get(id))?.task.task;
        let models = verifier_models(model, verifiers, &self.model)?;
        {
            let mut st = self.lock();
            if st.in_flight.contains_key(&task.id) {
                return Err(CaptainError::new(
                    ErrorCode::Conflict,
                    format!("task {} is already being verified", task.id),
                ));
            }
            st.in_flight.insert(task.id.clone(), Flight::Commands);
        }
        self.saved.set(
            &task.id,
            Saved {
                models: models.clone(),
                ..Saved::default()
            },
        );
        let out = self.verify_inner(&task, models).await;
        if out.is_err() || out.as_ref().is_ok_and(|o| o.verdict.is_some()) {
            let mut st = self.lock();
            if matches!(st.in_flight.get(&task.id), Some(Flight::Commands)) {
                st.in_flight.remove(&task.id);
            }
            drop(st);
            self.saved.done(&task.id, 0);
        }
        out
    }

    async fn jail(&self, cwd: &Path) -> Jail {
        worker_jail(&self.rt.config, &self.worktrees, cwd).await
    }

    async fn verify_inner(
        self: &Arc<Self>,
        task: &Task,
        models: Vec<String>,
    ) -> Result<VerifyOut, CaptainError> {
        self.supersede_fail_asks(&task.id)?;
        let worker = self.worker_of(&task.id)?;
        let place = self.worktrees.place(&task.id).await?;
        self.merge_finished_kids(&task.id, &place).await;
        let (base_sha, repo) = match &place {
            TaskPlace::Git { base_sha, repo, .. } => (Some(base_sha.clone()), Some(repo.clone())),
            TaskPlace::Plain { .. } => (None, None),
        };
        // Read at each verification, so a changed config.json applies without a restart. A tree
        // without a repository has no build or tests to run (§15.2): the verifier judges alone.
        let commands = repo.as_ref().map_or_else(Vec::new, |r| {
            let cfg = workspace_config::load(&self.rt.config.home);
            workspace_config::verify_commands_for(
                &cfg.verify,
                &workspace_config::workspace(&self.rt.config),
                Path::new(r),
            )
        });
        let mut results: Vec<CommandResult> = Vec::new();
        let jail = if commands.is_empty() {
            Jail::default()
        } else {
            self.jail(Path::new(place.path())).await
        };
        for command in &commands {
            let r = shell_command(command, Path::new(place.path()), self.timeout, &jail).await;
            let ok = r.ok;
            results.push(r);
            if !ok {
                break;
            }
        }
        if !commands.is_empty() {
            let failed = results.iter().find(|r| !r.ok);
            let verdict = self.record(&RecordVerdictParams {
                task_id: task.id.clone(),
                run_id: worker.as_ref().map(|w| w.id.clone()),
                verifier_run_id: None,
                stage: VerdictStage::Commands,
                result: if failed.is_none() {
                    VerdictResult::Pass
                } else {
                    VerdictResult::Fail
                },
                passed: None,
                total: None,
                summary: failed.map_or_else(
                    || format!("verify commands passed: {}", commands.join(", ")),
                    |f| format!("`{}` failed:\n{}", f.command, f.output),
                ),
            })?;
            if failed.is_some() {
                self.lock().in_flight.remove(&task.id);
                self.failed(task, &verdict, worker.as_ref()).await?;
                return Ok(VerifyOut {
                    verdict: Some(verdict),
                    verifier_run_id: None,
                    verifier_run_ids: Vec::new(),
                });
            }
        }
        // Dropped while the commands ran: the person spoke to the worker (#343).
        if !matches!(self.lock().in_flight.get(&task.id), Some(Flight::Commands)) {
            return Ok(VerifyOut {
                verdict: None,
                verifier_run_id: None,
                verifier_run_ids: Vec::new(),
            });
        }
        let mut brief = self.brief(task, base_sha.as_deref(), &commands)?;
        if let Some(b) = &base_sha {
            let lang = language_section(&self.worktrees, &task.id, place.path(), b).await;
            if !lang.is_empty() {
                brief = format!("{brief}\n\n{lang}");
            }
        }
        let runs = self.start_panel(&task.id, models, brief, false).await?;
        Ok(VerifyOut {
            verdict: None,
            verifier_run_id: runs.first().cloned(),
            verifier_run_ids: runs,
        })
    }

    /// A new verification answers the last one's `verify_fail` ask: it would otherwise stay in
    /// Needs you next to the new result (`t` in the TUI re-verifies straight from that ask).
    fn supersede_fail_asks(&self, task_id: &str) -> Result<(), CaptainError> {
        let open = self.store.query(|c| {
            c.ask_list(&AskListParams {
                task_id: Some(task_id.to_owned()),
                state: Some(AskState::Open),
                limit: Some(200),
                ..AskListParams::default()
            })
        })?;
        for ask in open
            .items
            .into_iter()
            .filter(|a| a.kind == AskKind::VerifyFail)
        {
            let p = DismissParams {
                id: ask.id,
                reason: Some("verified again".into()),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        }
        Ok(())
    }

    /// Starts the panel; the ids of the verifiers that started.
    fn start_panel(
        self: &Arc<Self>,
        task_id: &str,
        models: Vec<String>,
        brief: String,
        retried: bool,
    ) -> BoxFuture<'static, Result<Vec<String>, CaptainError>> {
        let me = Arc::clone(self);
        let task_id = task_id.to_owned();
        Box::pin(async move {
            let place = me.worktrees.place(&task_id).await?;
            me.merge_finished_kids(&task_id, &place).await;
            let before = me.worktrees.state_of(&place).await;
            let id = me.next_panel.fetch_add(1, Ordering::Relaxed);
            me.saved.set(
                &task_id,
                Saved {
                    panel: id,
                    models: models.clone(),
                    runs: Vec::new(),
                    before: Some(before.clone()),
                },
            );
            me.lock().in_flight.insert(
                task_id.clone(),
                Flight::Panel(Box::new(Panel {
                    id,
                    runs: Vec::new(),
                    verdicts: HashMap::new(),
                    silent: HashSet::new(),
                    models: models.clone(),
                    brief: brief.clone(),
                    before,
                    retried,
                    started: Instant::now(),
                    starting: true,
                })),
            );
            let mut started = Vec::new();
            for m in &models {
                let mut req =
                    StartRunRequest::new(&task_id, RunRole::Verifier, brief.clone(), m.clone());
                req.policy = Some(verifier_policy());
                match me.rt.run_control().start_run(req, "system").await {
                    Ok(run) => {
                        started.push(run.id.clone());
                        me.saved.add_run(&task_id, id, &run.id);
                        if let Some(p) = me.panel_mut(&mut me.lock(), &task_id, id) {
                            p.runs.push(run.id);
                        }
                    }
                    Err(err) if started.is_empty() => {
                        me.lock().in_flight.remove(&task_id);
                        me.saved.done(&task_id, id);
                        return Err(err);
                    }
                    // Verifiers already started still count; the panel is just smaller.
                    Err(err) => {
                        tracing::warn!(task = task_id, model = m, error = %err, "a cross-verifier failed to start");
                    }
                }
            }
            // Verifiers that answered while the rest were starting are judged now.
            let last = {
                let mut st = me.lock();
                me.panel_mut(&mut st, &task_id, id).and_then(|p| {
                    p.starting = false;
                    if p.answered() {
                        p.runs.last().cloned()
                    } else {
                        None
                    }
                })
            };
            if let Some(last) = last {
                me.settle(&task_id, id, &last);
            }
            Ok(started)
        })
    }

    /// A parent is verified once its last subtask is done, while that subtask's merge into the
    /// parent's branch may still be running: the merge would move HEAD under the panel and void its
    /// verdict. Merging here first (under the same per-parent lock) means the panel judges the
    /// merged work and a late merge finds nothing left to do.
    async fn merge_finished_kids(&self, task_id: &str, place: &TaskPlace) {
        if !matches!(place, TaskPlace::Git { .. }) {
            return;
        }
        if let Err(err) = self.worktrees.integrate(task_id).await {
            tracing::warn!(task = task_id, error = %err, "could not merge finished subtasks before verifying");
        }
    }

    #[allow(clippy::unused_self)]
    fn panel_mut<'a>(&self, st: &'a mut State, task_id: &str, id: u64) -> Option<&'a mut Panel> {
        match st.in_flight.get_mut(task_id) {
            Some(Flight::Panel(p)) if p.id == id => Some(p),
            _ => None,
        }
    }

    /// Trial verifiers' verdicts go to their trial, not to the task (§21.2).
    pub fn plug_trials(&self, trials: Arc<crate::domains::trials::Trials>) {
        let _ = self.trials.set(trials);
    }

    /// verdict.record by the verifier itself (perm: own run).
    pub fn record_from_verifier(
        &self,
        run_id: &str,
        p: &RecordParams,
    ) -> Result<Verdict, CaptainError> {
        let run = self.store.query(|c| c.run_get(run_id))?.run;
        if run.trial_id.is_some() && run.role == RunRole::Verifier {
            let Some(trials) = self.trials.get() else {
                return Err(CaptainError::new(
                    ErrorCode::DaemonUnavailable,
                    "trials are not running",
                ));
            };
            let out = trials.record_verdict(&run, p).unwrap_or_else(|| {
                Err(CaptainError::new(ErrorCode::Internal, "not a trial run"))
            })?;
            trials.after_verdict(&run.id);
            return Ok(out);
        }
        let Some(task_id) = run
            .task_id
            .clone()
            .filter(|_| run.role == RunRole::Verifier)
        else {
            return Err(CaptainError::new(
                ErrorCode::Forbidden,
                "verdict.record is for verifier runs",
            ));
        };
        let open = {
            let st = self.lock();
            matches!(
                st.in_flight.get(&task_id),
                Some(Flight::Panel(f)) if f.runs.contains(&run.id)
                    && !f.verdicts.contains_key(&run.id)
                    && !f.silent.contains(&run.id)
            )
        };
        if !open {
            return Err(CaptainError::new(
                ErrorCode::Conflict,
                "this verification already has a verdict",
            )
            .with_hint("record one verdict per verification"));
        }
        self.record(&RecordVerdictParams {
            run_id: self.worker_of(&task_id)?.map(|w| w.id),
            task_id,
            verifier_run_id: Some(run.id),
            stage: VerdictStage::Verifier,
            result: p.result,
            passed: p.passed,
            total: p.total,
            summary: p.summary.clone(),
        })
    }

    fn record(&self, p: &RecordVerdictParams) -> Result<Verdict, CaptainError> {
        Ok(self
            .store
            .command_as("system", |c, ctx| c.verdict_record(ctx, p))?
            .verdict)
    }

    /// Bus listener, under the store lock: only reads the batch.
    fn pick(&self, batch: &Committed) -> Vec<Seen> {
        let mut out = Vec::new();
        for e in batch.0.iter() {
            let j = &e.json;
            let kind = j.get("type").and_then(Value::as_str).unwrap_or_default();
            let actor = j.get("actor").and_then(Value::as_str).unwrap_or_default();
            match kind {
                "task.verdict_recorded" => {
                    let v = j
                        .get("payload")
                        .and_then(|p| p.get("verdict"))
                        .and_then(|v| serde_json::from_value::<Verdict>(v.clone()).ok());
                    if let Some(v) = v.filter(|v| v.verifier_run_id.is_some()) {
                        out.push(Seen::Verdict(v));
                    }
                }
                "ask.answered" if actor.starts_with("run:") => {
                    out.push(Seen::LeaderAnswer(e.entity_id.clone()));
                }
                "ask.answered" if actor == "user" => {
                    out.push(Seen::PersonAnswer(e.entity_id.clone()));
                }
                // An agent handing its task over starts a verification; a person setting verify
                // does not (they may be about to judge it themselves, or will run
                // `capi task verify`).
                "task.updated" if self.auto && actor.starts_with("run:") => {
                    let intent = j
                        .get("payload")
                        .and_then(|p| p.get("after"))
                        .and_then(|a| a.get("intent"))
                        .and_then(Value::as_str);
                    if intent == Some("verify") {
                        out.push(Seen::HandedOver(e.entity_id.clone()));
                    }
                }
                _ => {}
            }
        }
        out
    }

    async fn on_seen(self: Arc<Self>, seen: Vec<Seen>) {
        for s in seen {
            let res = match s {
                Seen::Verdict(v) => {
                    self.on_verdict(&v);
                    Ok(())
                }
                Seen::LeaderAnswer(id) => self.after_leader_answer(&id),
                Seen::PersonAnswer(id) => self.after_person_answer(&id).await,
                Seen::HandedOver(task) => {
                    if !self.lock().in_flight.contains_key(&task) {
                        let me = Arc::clone(&self);
                        tokio::spawn(async move {
                            if let Err(err) = me.verify(&task, None, None).await {
                                tracing::error!(task, error = %err, "automatic verification failed to start");
                            }
                        });
                    }
                    Ok(())
                }
            };
            if let Err(err) = res {
                tracing::warn!(error = %err, "could not act on a verification event");
            }
        }
    }

    fn on_verdict(self: &Arc<Self>, v: &Verdict) {
        let Some(run_id) = v.verifier_run_id.clone() else {
            return;
        };
        let panel = {
            let mut st = self.lock();
            match st.in_flight.get_mut(&v.task_id) {
                Some(Flight::Panel(p)) if p.runs.contains(&run_id) => {
                    p.verdicts.insert(run_id.clone(), v.clone());
                    Some(p.id)
                }
                _ => None,
            }
        };
        if let Some(id) = panel {
            self.settle(&v.task_id, id, &run_id);
        }
    }

    /// A leader that answers a failed check ("this is out of scope", "I'll re-verify once the
    /// sibling merges") and then waits left the tree still for minutes on the Mac mini (12/17):
    /// nothing else verifies a task nobody is working on. So its answer re-verifies it;
    /// [`MAX_FAILED_CHECKS`] bounds the rounds before the person decides.
    fn after_leader_answer(self: &Arc<Self>, ask_id: &str) -> Result<(), CaptainError> {
        let ask = self.store.query(|c| c.ask_get(ask_id))?.ask;
        if ask.kind != AskKind::VerifyFail || ask.route_to == "user" {
            return Ok(());
        }
        if let Some(task) = ask.task_id {
            self.recheck_if_idle(&task, "a leader answer")?;
        }
        Ok(())
    }

    /// The person answered a failed check routed to them (12/17: the answer reached nobody and
    /// nothing checked again). A live worker hears it from the asks domain as the person's words.
    /// The tree's leader is told here and the task is checked again once that leader's turn ends
    /// with nobody working on it; without a leader, at once.
    async fn after_person_answer(self: &Arc<Self>, ask_id: &str) -> Result<(), CaptainError> {
        let ask = self.store.query(|c| c.ask_get(ask_id))?.ask;
        let (AskKind::VerifyFail, Some(task_id)) = (ask.kind, &ask.task_id) else {
            return Ok(());
        };
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        let Some(leader) = self.asks.leader_for(&task.id)? else {
            return self.recheck_if_idle(&task.id, "the person's answer");
        };
        self.lock()
            .after_turn_of
            .entry(leader.id.clone())
            .or_default()
            .push(task.id.clone());
        let text = format!(
            "[captain] The person answered the failed check of \"{}\" ({}):\n{}\n\nAct on it now (add a subtask, or tell its worker what to change). When your turn ends with nobody working on the task, Captain checks it again.",
            task.title,
            short_id(&task.id),
            ask.answer.unwrap_or_default()
        );
        self.rt
            .run_control()
            .send_to_run(&leader.id, &text, Origin::System)
            .await?;
        Ok(())
    }

    /// Check a task again when nobody works on it: no live worker, no open subtask.
    fn recheck_if_idle(
        self: &Arc<Self>,
        task_id: &str,
        why: &'static str,
    ) -> Result<(), CaptainError> {
        if !self.auto {
            return Ok(());
        }
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        if task.intent != TaskIntent::Todo || self.lock().in_flight.contains_key(&task.id) {
            return Ok(());
        }
        // A live worker hears the answer and hands the task over again itself.
        if self.worker_of(&task.id)?.is_some_and(|w| w.state.is_live()) {
            return Ok(());
        }
        if self.open_kids(&task.id)? {
            return Ok(());
        }
        let me = Arc::clone(self);
        tokio::spawn(async move {
            if let Err(err) = me.verify(&task.id, None, None).await {
                tracing::error!(task = task.id, after = why, error = %err, "re-verification failed to start");
            }
        });
        Ok(())
    }

    fn open_kids(&self, task_id: &str) -> Result<bool, CaptainError> {
        Ok(self
            .store
            .query(captain_core::Core::task_nodes)?
            .values()
            .any(|n| {
                n.task.parent_id.as_deref() == Some(task_id)
                    && n.task.archived_at.is_none()
                    && !matches!(n.task.intent, TaskIntent::Done | TaskIntent::Cancelled)
            }))
    }

    fn on_run_changed(self: &Arc<Self>, run: &Run) {
        let ended = run.state == RunState::Idle || run.state.is_terminal();
        let waiting = if ended {
            self.lock().after_turn_of.remove(&run.id)
        } else {
            None
        };
        if let Some(tasks) = waiting {
            for t in tasks {
                if let Err(err) = self.recheck_if_idle(&t, "the person's answer") {
                    tracing::warn!(task = t, error = %err, "could not check a task again");
                }
            }
            return;
        }
        if run.role != RunRole::Verifier || !ended {
            return;
        }
        let Some(task_id) = &run.task_id else { return };
        // A headless verifier goes idle after its one turn. Without a verdict by then it never
        // will.
        let panel = {
            let mut st = self.lock();
            match st.in_flight.get_mut(task_id) {
                Some(Flight::Panel(p))
                    if p.runs.contains(&run.id)
                        && !p.verdicts.contains_key(&run.id)
                        && !p.silent.contains(&run.id) =>
                {
                    p.silent.insert(run.id.clone());
                    Some(p.id)
                }
                _ => None,
            }
        };
        if let Some(id) = panel {
            self.settle(task_id, id, &run.id);
        }
    }

    /// One verifier has answered (or gone quiet): stop it, and act once the whole panel has.
    fn settle(self: &Arc<Self>, task_id: &str, panel: u64, run_id: &str) {
        let me = Arc::clone(self);
        let task_id = task_id.to_owned();
        let run_id = run_id.to_owned();
        tokio::spawn(async move {
            if let Err(err) = me.settle_inner(&task_id, panel, &run_id).await {
                tracing::error!(task = task_id, error = %err, "acting on a verdict failed");
            }
        });
    }

    async fn settle_inner(
        self: &Arc<Self>,
        task_id: &str,
        panel: u64,
        run_id: &str,
    ) -> Result<(), CaptainError> {
        self.stop_quietly(run_id).await;
        let flight = {
            let mut st = self.lock();
            match st.in_flight.get(task_id) {
                Some(Flight::Panel(p)) if p.id == panel && !p.starting && p.answered() => {
                    let p = (**p).clone();
                    st.in_flight.remove(task_id);
                    p
                }
                _ => return Ok(()),
            }
        };
        let out = self.act_on(task_id, flight).await;
        // A new panel started in its place has its own entry; that one stays.
        self.saved.done(task_id, panel);
        out
    }

    /// The whole panel has answered: check the worktree, retry once if needed, else judge.
    async fn act_on(self: &Arc<Self>, task_id: &str, flight: Panel) -> Result<(), CaptainError> {
        let place = self.worktrees.place(task_id).await?;
        if self.worktrees.state_of(&place).await != flight.before {
            if self.worker_still_working(task_id, flight.started).await? {
                return Ok(());
            }
            // Undo it and check once more; a second offence, or a change that can't be undone
            // safely, goes to the person (#175).
            let restored = !flight.retried && self.worktrees.restore(&place, &flight.before).await;
            if !restored {
                return self.void(task_id);
            }
            tracing::warn!(
                task = task_id,
                "a verifier changed the worktree; undone, checking again"
            );
            self.start_panel(task_id, flight.models, flight.brief, true)
                .await?;
            return Ok(());
        }
        if !flight.silent.is_empty() && !flight.retried {
            // Haiku sometimes ends its turn without the one command that matters; once more, fresh.
            tracing::warn!(
                task = task_id,
                "verifier ended without a verdict; starting it again"
            );
            self.start_panel(task_id, flight.models, flight.brief, true)
                .await?;
            return Ok(());
        }
        self.judged(task_id, &flight).await
    }

    /// Verifications the last daemon left unfinished (#245). Its verifiers are gone: the runs
    /// reconciler marks them interrupted and does not resume them. A panel that had all answered
    /// is judged on those verdicts; anything less starts over.
    async fn recover(self: Arc<Self>, pending: HashMap<String, Saved>) {
        for (task_id, saved) in pending {
            if let Err(err) = self.recover_one(&task_id, saved).await {
                tracing::warn!(task = task_id, error = %err, "could not finish a verification cut short by a restart");
                let id = short_id(&task_id);
                let _ = self.stuck(
                    &task_id,
                    format!(
                        "Verification of {id} was cut short by a daemon restart and could not be finished or started again ({}). Verify it again: `capi task verify {id}`.",
                        err.body.message
                    ),
                );
            }
        }
    }

    async fn recover_one(
        self: &Arc<Self>,
        task_id: &str,
        saved: Saved,
    ) -> Result<(), CaptainError> {
        let Ok(got) = self.store.query(|c| c.task_get(task_id)) else {
            self.saved.forget(task_id);
            return Ok(());
        };
        let task = got.task.task;
        if task.archived_at.is_some()
            || matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled)
            || self.lock().in_flight.contains_key(task_id)
        {
            self.saved.forget(task_id);
            return Ok(());
        }
        let verdicts: HashMap<String, Verdict> = self
            .store
            .query(|c| c.verdict_list(task_id))?
            .into_iter()
            .filter_map(|v| {
                let r = v.verifier_run_id.clone()?;
                saved.runs.contains(&r).then_some((r, v))
            })
            .collect();
        let answered =
            !saved.runs.is_empty() && saved.runs.iter().all(|r| verdicts.contains_key(r));
        if answered {
            let place = self.worktrees.place(task_id).await?;
            let unchanged = match &saved.before {
                Some(b) => self.worktrees.state_of(&place).await == *b,
                None => true,
            };
            if unchanged {
                tracing::info!(
                    task = task_id,
                    "judging a verification a daemon restart cut short"
                );
                let panel = Panel {
                    id: 0,
                    runs: saved.runs,
                    verdicts,
                    silent: HashSet::new(),
                    models: saved.models,
                    brief: String::new(),
                    before: saved.before.unwrap_or_default(),
                    retried: true,
                    started: Instant::now(),
                    starting: false,
                };
                let out = self.judged(task_id, &panel).await;
                self.saved.forget(task_id);
                return out;
            }
        }
        tracing::info!(
            task = task_id,
            "verifying again after a daemon restart cut it short"
        );
        self.saved.forget(task_id);
        let models = (!saved.models.is_empty()).then_some(saved.models);
        self.verify(task_id, None, models.as_deref())
            .await
            .map(|_| ())
    }

    /// A verifier changed the worktree it was judging: its verdict counts for nothing.
    fn void(&self, task_id: &str) -> Result<(), CaptainError> {
        let id = short_id(task_id);
        self.stuck(
            task_id,
            format!(
                "The worktree of {id} changed while it was being verified (its HEAD or files differ from when the check started), so the verdict is void. The verifier or the worker changed it: look at `git status` and `git log` there, undo what should not be there, and verify again (`capi task verify {id}`)."
            ),
        )
    }

    fn stuck(&self, task_id: &str, body: String) -> Result<(), CaptainError> {
        let p = CreateAskParams {
            body,
            task_id: Some(task_id.to_owned()),
            kind: Some(AskKind::Stuck),
            route_to: Some("user".into()),
            ..CreateAskParams::default()
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        Ok(())
    }

    async fn judged(&self, task_id: &str, flight: &Panel) -> Result<(), CaptainError> {
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        let worker = self.worker_of(&task.id)?;
        let verdicts: Vec<Verdict> = flight
            .runs
            .iter()
            .filter_map(|r| flight.verdicts.get(r).cloned())
            .collect();
        if !flight.silent.is_empty() {
            let mut silent: Vec<&String> = flight.silent.iter().collect();
            silent.sort();
            let quiet = silent
                .iter()
                .map(|r| short_id(r))
                .collect::<Vec<_>>()
                .join(", ");
            let first = silent.first().map(|r| short_id(r)).unwrap_or_default();
            let others = if verdicts.is_empty() {
                String::new()
            } else {
                format!("\nThe others said:\n{}", self.panel_lines(&verdicts))
            };
            return self.stuck(
                task_id,
                format!(
                    "The verifier {quiet} stopped without a verdict. Look at its output (`capi run log {first}`) and verify again (`capi task verify {}`).{others}",
                    short_id(task_id)
                ),
            );
        }
        let results: HashSet<VerdictResult> = verdicts.iter().map(|v| v.result).collect();
        if results.len() > 1 {
            // Cross-verify disagreed: say who judged what and leave the call to whoever answers
            // for it.
            let p = CreateAskParams {
                body: format!(
                    "Verifiers disagree on \"{}\":\n{}\nDecide: `capi task set {} --intent done`, or send it back to the worker.",
                    task.title,
                    self.panel_lines(&verdicts),
                    short_id(task_id)
                ),
                task_id: Some(task.id.clone()),
                run_id: worker.as_ref().map(|w| w.id.clone()),
                kind: Some(AskKind::VerifyFail),
                route_to: Some(self.asks.route_for(&task.id)?),
                request_id: None,
            };
            self.store
                .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
            return Ok(());
        }
        let Some(first) = verdicts.first() else {
            return Ok(());
        };
        if first.result != VerdictResult::Pass {
            // Agreeing on a non-pass: report the lowest score, and every verifier's reasons.
            let lowest = verdicts.iter().fold(first, |a, b| {
                if b.passed.unwrap_or(0) < a.passed.unwrap_or(0) {
                    b
                } else {
                    a
                }
            });
            let combined = if verdicts.len() == 1 {
                lowest.clone()
            } else {
                Verdict {
                    summary: self.panel_lines(&verdicts),
                    ..lowest.clone()
                }
            };
            return self.failed(&task, &combined, worker.as_ref()).await;
        }
        // A person re-verifying a task that an earlier fail sent back to todo (TUI `t`) means it to
        // finish on a pass too (Mac mini 12/17), unless subtasks under it are still open.
        if task.intent == TaskIntent::Verify
            || (task.intent == TaskIntent::Todo && !self.open_kids(&task.id)?)
        {
            self.set_intent(&task, TaskIntent::Done)?;
        }
        Ok(())
    }

    fn set_intent(&self, task: &Task, intent: TaskIntent) -> Result<(), CaptainError> {
        let p = UpdateParams {
            id: task.id.clone(),
            expect_version: task.version,
            patch: TaskPatch {
                intent: Some(intent),
                ..TaskPatch::default()
            },
        };
        // Its worker is stopped by the finished-tasks job, as for a task finished any other way.
        self.store
            .command_as("system", |c, ctx| c.task_update(ctx, &p))?;
        Ok(())
    }

    /// One line per verifier: its model, result, score and summary.
    fn panel_lines(&self, verdicts: &[Verdict]) -> String {
        verdicts
            .iter()
            .map(|v| {
                let model = v
                    .verifier_run_id
                    .as_ref()
                    .and_then(|r| self.store.query(|c| c.run_get(r)).ok())
                    .map_or_else(|| "?".to_owned(), |r| r.run.model);
                let score = match (v.passed, v.total) {
                    (Some(p), Some(t)) => format!(" {p}/{t}"),
                    _ => String::new(),
                };
                format!("- {model}: {}{score}: {}", v.result.as_str(), v.summary)
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    async fn failed(
        &self,
        task: &Task,
        verdict: &Verdict,
        worker: Option<&Run>,
    ) -> Result<(), CaptainError> {
        let score = match (verdict.passed, verdict.total) {
            (Some(p), Some(t)) => format!(" ({p}/{t})"),
            _ => String::new(),
        };
        let head = format!(
            "Verification of \"{}\" {}{score}",
            task.title,
            verdict.result.as_str()
        );
        // A tree whose fixes don't converge (each check finds something new, the leader adds a
        // draft, round after round: Mac mini 12/17) goes to the person after a few rounds.
        let rounds = self
            .store
            .query(|c| c.verdict_list(&task.id))?
            .iter()
            .filter(|v| v.stage == VerdictStage::Verifier && v.result != VerdictResult::Pass)
            .count();
        let too_many = rounds >= MAX_FAILED_CHECKS;
        let p = CreateAskParams {
            body: if too_many {
                format!(
                    "{head} (failed check {rounds}; fixes are not converging, so this comes to you):\n{}",
                    verdict.summary
                )
            } else {
                format!("{head}:\n{}", verdict.summary)
            },
            task_id: Some(task.id.clone()),
            run_id: worker.map(|w| w.id.clone()),
            kind: Some(AskKind::VerifyFail),
            route_to: Some(if too_many {
                "user".into()
            } else {
                self.asks.route_for(&task.id)?
            }),
            request_id: None,
        };
        self.store
            .command_as("system", |c, ctx| c.ask_create(ctx, &p))?;
        // Back to work: the worker fixes it and hands it over again, which verifies again. A done
        // task that a person checks again (TUI `t`) and that no longer holds reopens too: left
        // done, the failed check reached nobody who would act on it (Mac mini 12/17).
        let now = self.store.query(|c| c.task_get(&task.id))?.task.task;
        if matches!(now.intent, TaskIntent::Verify | TaskIntent::Done) {
            self.set_intent(&now, TaskIntent::Todo)?;
        }
        if let Some(w) = worker.filter(|w| w.state.is_live()) {
            let text = format!(
                "[captain] {head}:\n{}\n\nFix this, then set the task to verify again.",
                verdict.summary
            );
            if let Err(err) = self
                .rt
                .run_control()
                .send_to_run(&w.id, &text, Origin::System)
                .await
            {
                tracing::warn!(run = w.id, error = %err, "could not tell the worker");
            }
        }
        Ok(())
    }

    async fn stop_quietly(&self, run_id: &str) {
        match self.store.query(|c| c.run_get(run_id)) {
            Ok(r) if r.run.state.is_live() => {
                let opts = StopOptions {
                    finished: true,
                    ..StopOptions::default()
                };
                if let Err(err) = self.rt.run_control().stop_run(run_id, opts).await {
                    tracing::warn!(run = run_id, error = %err, "could not stop a run after verification");
                }
            }
            Ok(_) => {}
            Err(err) => {
                tracing::warn!(run = run_id, error = %err, "could not stop a run after verification");
            }
        }
    }

    /// The task's newest worker run.
    fn worker_of(&self, task_id: &str) -> Result<Option<Run>, CaptainError> {
        Ok(self
            .store
            .query(|c| {
                c.run_list(&RunListParams {
                    task_id: Some(task_id.to_owned()),
                    limit: Some(50),
                    ..RunListParams::default()
                })
            })?
            .items
            .into_iter()
            .find(|r| r.role == RunRole::Worker))
    }

    fn brief(
        &self,
        task: &Task,
        base_sha: Option<&str>,
        commands: &[String],
    ) -> Result<String, CaptainError> {
        let (evidence, typed, task_brief) = self.store.query(|c| {
            let history = c.task_history(&HistoryParams {
                id: task.id.clone(),
                limit: Some(200),
                cursor: None,
            })?;
            let logged: Vec<String> = history
                .items
                .into_iter()
                .filter(|i| i.kind == "task.logged")
                .map(|i| i.text)
                .collect();
            let evidence: Vec<String> = logged
                .iter()
                .filter_map(|t| {
                    t.strip_prefix("evidence:")
                        .map(|e| format!("- {}", e.trim()))
                })
                .collect();
            let typed: Vec<String> = logged
                .iter()
                .filter_map(|t| t.strip_prefix("note: "))
                .filter(|t| t.starts_with(TYPED_MARK))
                .map(|t| format!("- {t}"))
                .collect();
            Ok((evidence, typed, c.task_brief(&task.id)?.brief))
        })?;
        let check = [
            "## How to check".to_owned(),
            base_sha.map_or_else(
                || "- What it produced: the files the evidence names; `ls -la` and read them.".to_owned(),
                |b| format!("- What changed: `git status`, `git log --oneline {b}..HEAD`, `git diff {b}` (includes uncommitted work)."),
            ),
            if base_sha.is_none() {
                "- There is no repository, so no build or test commands.".to_owned()
            } else if commands.is_empty() {
                // Dogfood #305: nobody ran the repository's own linters and the PR would fail them.
                "- No verify commands are configured for this repository. If the worker's evidence names none of the repository's own checks (the linters, formatters and tests its config sets), run the ones that only read (e.g. a linter without --fix) and say in the summary what they report.".to_owned()
            } else {
                format!(
                    "- These already passed here: {}.",
                    commands.iter().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", ")
                )
            },
            if evidence.is_empty() {
                "- The worker logged no evidence.".to_owned()
            } else {
                format!("- The worker's evidence:\n{}", evidence.join("\n"))
            },
        ]
        .join("\n");
        let report = [
            "## Report",
            // Mac mini 12/17: a verifier judged a sentence of the brief ("exactly once") as a
            // criterion and returned partial four times. Only the acceptance criteria count.
            "Count the acceptance criteria: only the items the task lists as its acceptance criteria. The rest of the brief is context, not something to judge. For each, decide from what you read whether it holds. Then run exactly once:",
            "`capi verdict record --result <pass|partial|fail> --passed <criteria met> --total <criteria> --summary \"<one line per criterion that does not hold, with why; or: all N criteria hold>\"`",
            "pass = every criterion holds; partial = some do; fail = none do, or the work is missing.",
            // Mac mini 12/17: each round a verifier found a new formatting nit, the leader added a
            // draft to fix it, and the root never passed.
            "Judge only what the criteria say. Style, formatting or wording a criterion does not ask for never lowers the result; mention it at the end of the summary as a note if it matters.",
            "You may run the code to check it (it runs in a sandbox); do not change, create or commit any file in this directory: Captain compares it before and after, and a verifier that changed it has its verdict thrown away. A few dangerous commands (force pushes, merges, sudo…) are refused. If a command is refused or fails, judge from what you can read, and say so in the summary. Always record a verdict before you stop, even an uncertain one.",
        ]
        .join("\n\n");
        Ok([
            format!("# Verify: {}", task.title),
            if base_sha.is_none() {
                "Another agent did this task in this directory: a plain folder (no git) that the task tree shares, so earlier tasks’ files may be here too. Judge whether the work meets every acceptance criterion. Do not change any file.".to_owned()
            } else {
                "Another agent did this task in this directory (its git worktree). Judge whether the work meets every acceptance criterion. Do not change any file.".to_owned()
            },
            format!("## The task as the worker got it\n\n{task_brief}"),
            // Dogfood #302: the person told the worker in its terminal to drop an example; the
            // verifier never saw it and returned partial for the missing example.
            if typed.is_empty() {
                String::new()
            } else {
                format!(
                    "## What the person told the agents directly\n\nThe person typed this into an agent's terminal while working on the task. Where it narrows or changes the brief or a criterion, judge against the person's words.\n{}",
                    typed.join("\n")
                )
            },
            check,
            report,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n"))
    }
}

impl Domain for Verify {
    fn name(&self) -> &'static str {
        "verify"
    }

    fn register(self: Arc<Self>, reg: &mut Registry) -> Result<(), CaptainError> {
        let me = Arc::clone(&self);
        reg.method("task.verify", move |p: VerifyParams, call: Call| {
            let me = Arc::clone(&me);
            async move {
                if call.opts.dry_run {
                    return Err(CaptainError::new(
                        ErrorCode::Validation,
                        "task.verify has no dry run: it runs checks",
                    ));
                }
                me.verify(&p.id, p.model.as_deref(), p.verifiers.as_deref())
                    .await
            }
        })?;
        let me = Arc::clone(&self);
        reg.sync("verdict.record", move |p: RecordParams, call: &Call| {
            let run = call.caller.run.as_ref().ok_or_else(|| {
                CaptainError::new(ErrorCode::Forbidden, "verdict.record is for verifiers")
            })?;
            Ok(serde_json::json!({ "verdict": me.record_from_verifier(&run.id, &p)? }))
        })
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let me = Arc::clone(&self);
        let on_commit = self.rt.bus.on(move |b: &Committed| {
            let seen = me.pick(b);
            if !seen.is_empty() {
                tokio::spawn(Arc::clone(&me).on_seen(seen));
            }
        });
        let me = Arc::clone(&self);
        let on_run = self
            .rt
            .bus
            .on(move |RunChanged(run): &RunChanged| me.on_run_changed(run));
        self.lock().subs.extend([on_commit, on_run]);
        let pending = self.saved.load();
        if !pending.is_empty() {
            tokio::spawn(Arc::clone(&self).recover(pending));
        }
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.lock().subs.clear();
        Box::pin(async {})
    }
}

/// The worker's sandbox for verify commands (§22.5), also used by trials, unless
/// `CAPTAIN_SANDBOX=0` turned every sandbox off for debugging.
pub(crate) async fn worker_jail(
    cfg: &crate::config::DaemonConfig,
    worktrees: &Worktrees,
    cwd: &Path,
) -> Jail {
    let host = cfg.vars();
    if cfg.var("CAPTAIN_SANDBOX") == Some("0") {
        return Jail::new(host, None);
    }
    let paths = JailPaths {
        captain_home: cfg.home.clone(),
        socket_path: cfg.socket_path.clone(),
        git_common_dir: worktrees.common_dir(cwd).await,
        cwd: cwd.to_path_buf(),
        tmp_dirs: tmp_dirs(host),
    };
    Jail::new(host, Some(&paths))
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests {
    use super::*;
    use crate::caller::{Caller, CallerRun};
    use crate::domain::CallOptions;
    use crate::testkit::{Harness, RunCall, settle};
    use serde_json::json;

    async fn task(h: &Harness) -> String {
        h.ok(
            "task.create",
            json!({"title": "t", "brief": "do it", "acceptance": "1. it works"}),
        )
        .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    fn config(h: &Harness, cfg: &serde_json::Value) {
        std::fs::create_dir_all(&h.rt.config.home).unwrap();
        std::fs::write(h.rt.config.home.join("config.json"), cfg.to_string()).unwrap();
    }

    fn started(h: &Harness) -> Vec<StartRunRequest> {
        h.runs
            .calls()
            .into_iter()
            .filter_map(|c| match c {
                RunCall::Start(r) => Some(r),
                _ => None,
            })
            .collect()
    }

    fn verifier(run_id: &str, task: &str) -> Caller {
        Caller {
            token: None,
            actor: format!("run:{run_id}"),
            kind: captain_protocol::Role::Verifier,
            run: Some(CallerRun {
                id: run_id.to_owned(),
                role: captain_protocol::Role::Verifier,
                task_id: Some(task.to_owned()),
                trial_id: None,
            }),
        }
    }

    async fn ended(h: &Harness, run_id: &str) {
        let run = h.store.query(|c| c.run_get(run_id)).unwrap().run;
        h.rt.bus.emit(&RunChanged(Run {
            state: RunState::Idle,
            ..run
        }));
        settle().await;
    }

    async fn record(h: &Harness, run_id: &str, task: &str, v: serde_json::Value) {
        h.call_as(
            &verifier(run_id, task),
            "verdict.record",
            v,
            CallOptions::default(),
        )
        .await
        .unwrap();
        settle().await;
    }

    /// Spawned work here runs git: give it real time, not just yields.
    async fn until(mut cond: impl FnMut() -> bool) {
        for _ in 0..250 {
            if cond() {
                return;
            }
            settle().await;
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    }

    fn intent(h: &Harness, id: &str) -> TaskIntent {
        h.store.query(|c| c.task_get(id)).unwrap().task.task.intent
    }

    fn asks(h: &Harness, id: &str) -> Vec<captain_core::Ask> {
        h.store
            .query(|c| {
                c.ask_list(&AskListParams {
                    task_id: Some(id.to_owned()),
                    ..AskListParams::default()
                })
            })
            .unwrap()
            .items
    }

    #[tokio::test]
    async fn a_failing_command_fails_without_a_verifier() {
        let h = Harness::new(true).await;
        config(
            &h,
            &json!({"verify": {"commands": ["true", "echo nope; exit 3"]}}),
        );
        let id = task(&h).await;
        let out = h.ok("task.verify", json!({"id": id})).await;
        assert_eq!(out["verdict"]["result"], "fail");
        assert_eq!(out["verdict"]["stage"], "commands");
        let summary = out["verdict"]["summary"].as_str().unwrap();
        assert!(
            summary.starts_with("`echo nope; exit 3` failed:\nnope"),
            "{summary}"
        );
        assert!(started(&h).is_empty());
        let a = asks(&h, &id);
        assert_eq!(a[0].kind, AskKind::VerifyFail);
        assert_eq!(a[0].route_to, "user");
        // A new verification supersedes the last failure.
        h.ok("task.verify", json!({"id": id})).await;
        let a = asks(&h, &id);
        assert_eq!(a.iter().filter(|a| a.state == AskState::Open).count(), 1);
        assert!(a.iter().any(|a| a.state == AskState::Dismissed));
    }

    #[tokio::test]
    async fn a_pass_finishes_the_task_and_a_verdict_counts_once() {
        let h = Harness::new(true).await;
        let id = task(&h).await;
        let worker = h.agent(RunRole::Worker, Some(&id));
        let v = h.ok("task.get", json!({"id": id})).await["task"]["version"].clone();
        h.call_as(
            &worker,
            "task.update",
            json!({"id": id, "expectVersion": v, "patch": {"intent": "verify"}}),
            CallOptions::default(),
        )
        .await
        .unwrap();
        let out = h.ok("task.verify", json!({"id": id})).await;
        let run = out["verifierRunId"].as_str().unwrap().to_owned();
        let req = &started(&h)[0];
        assert_eq!(req.role, RunRole::Verifier);
        assert!(req.brief.contains("## The task as the worker got it"));
        assert!(
            req.brief
                .contains("- No verify commands are configured for this repository.")
        );
        let busy = h.user("task.verify", json!({"id": id})).await.unwrap_err();
        assert_eq!(busy.code, ErrorCode::Conflict);
        record(
            &h,
            &run,
            &id,
            json!({"result": "pass", "passed": 1, "total": 1, "summary": "all 1 criteria hold"}),
        )
        .await;
        until(|| intent(&h, &id) == TaskIntent::Done).await;
        assert_eq!(intent(&h, &id), TaskIntent::Done);
        assert!(h.runs.calls().contains(&RunCall::Stop(run.clone())));
        let again = h
            .call_as(
                &verifier(&run, &id),
                "verdict.record",
                json!({"result": "fail", "summary": "x"}),
                CallOptions::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(again.code, ErrorCode::Conflict);
    }

    #[tokio::test]
    async fn a_fail_reopens_the_task_and_tells_the_worker() {
        let h = Harness::new(true).await;
        let id = task(&h).await;
        let worker = h.agent(RunRole::Worker, Some(&id)).run.unwrap().id;
        let out = h.ok("task.verify", json!({"id": id})).await;
        let run = out["verifierRunId"].as_str().unwrap().to_owned();
        record(
            &h,
            &run,
            &id,
            json!({"result": "partial", "passed": 0, "total": 1, "summary": "it does not work"}),
        )
        .await;
        until(|| {
            !asks(&h, &id).is_empty()
                && intent(&h, &id) == TaskIntent::Todo
                && h.runs
                    .calls()
                    .iter()
                    .any(|c| matches!(c, RunCall::Send(..)))
        })
        .await;
        let a = asks(&h, &id);
        assert_eq!(a[0].kind, AskKind::VerifyFail);
        assert_eq!(
            a[0].body,
            "Verification of \"t\" partial (0/1):\nit does not work"
        );
        assert!(h.runs.calls().iter().any(|c| matches!(c, RunCall::Send(to, text) if *to == worker && text.ends_with("Fix this, then set the task to verify again."))));
        assert_eq!(intent(&h, &id), TaskIntent::Todo);
    }

    #[tokio::test]
    async fn a_silent_verifier_runs_once_more_then_comes_to_the_person() {
        let h = Harness::new(true).await;
        let id = task(&h).await;
        let first = h.ok("task.verify", json!({"id": id})).await["verifierRunId"]
            .as_str()
            .unwrap()
            .to_owned();
        ended(&h, &first).await;
        until(|| started(&h).len() == 2).await;
        assert_eq!(started(&h).len(), 2);
        let second = h
            .store
            .query(captain_core::Core::runs_active)
            .unwrap()
            .into_iter()
            .map(|r| r.run)
            .rfind(|r| r.role == RunRole::Verifier && r.id != first)
            .unwrap();
        ended(&h, &second.id).await;
        until(|| !asks(&h, &id).is_empty()).await;
        let a = asks(&h, &id);
        assert_eq!(a[0].kind, AskKind::Stuck);
        assert!(
            a[0].body.contains("stopped without a verdict"),
            "{}",
            a[0].body
        );
    }

    #[tokio::test]
    async fn a_verifier_that_changes_the_worktree_is_undone_and_checked_again() {
        let h = Harness::new(true).await;
        let id = task(&h).await;
        let run = h.ok("task.verify", json!({"id": id})).await["verifierRunId"]
            .as_str()
            .unwrap()
            .to_owned();
        let place = h.domains.worktrees.place(&id).await.unwrap();
        let stray = Path::new(place.path()).join("stray.txt");
        std::fs::write(&stray, "x").unwrap();
        record(&h, &run, &id, json!({"result": "pass", "summary": "ok"})).await;
        until(|| started(&h).len() == 2).await;
        assert!(!stray.exists(), "#175: the change is undone");
        assert_eq!(started(&h).len(), 2, "and the task checked again");
        assert_ne!(intent(&h, &id), TaskIntent::Done);
    }

    #[test]
    fn models_come_from_one_flag_or_the_other() {
        assert_eq!(verifier_models(None, None, "haiku").unwrap(), ["haiku"]);
        assert_eq!(
            verifier_models(Some("opus"), None, "haiku").unwrap(),
            ["opus"]
        );
        let list = ["haiku, sonnet".to_owned(), "opus".to_owned()];
        assert_eq!(
            verifier_models(None, Some(&list), "x").unwrap(),
            ["haiku", "sonnet", "opus"]
        );
        assert!(verifier_models(Some("a"), Some(&list), "x").is_err());
    }

    #[tokio::test]
    async fn the_brief_quotes_what_the_person_typed_in_a_terminal() {
        let h = Harness::new(true).await;
        let t = task(&h).await;
        let typed = format!("{TYPED_MARK} worker r_1 (take-over): one example is enough");
        h.ok("task.log", json!({"id": t, "kind": "note", "text": typed}))
            .await;
        h.ok(
            "task.log",
            json!({"id": t, "kind": "note", "text": "other note"}),
        )
        .await;
        let task = h.store.query(|c| c.task_get(&t)).unwrap().task.task;
        let brief = h.domains.verify.brief(&task, Some("abc"), &[]).unwrap();
        assert!(
            brief.contains("## What the person told the agents directly"),
            "{brief}"
        );
        assert!(brief.contains(&format!("- {typed}")), "{brief}");
        assert!(!brief.contains("other note"), "{brief}");
        let plain = task_without_notes(&h).await;
        let brief = h.domains.verify.brief(&plain, Some("abc"), &[]).unwrap();
        assert!(!brief.contains("told the agents directly"), "{brief}");
        assert!(!brief.contains("\n\n\n"), "{brief}");
    }

    async fn task_without_notes(h: &Harness) -> Task {
        let t = task(h).await;
        h.store.query(|c| c.task_get(&t)).unwrap().task.task
    }
}
