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

use captain_adapters::{PermissionMode, RunPolicy};
use captain_core::domains::asks::DismissParams;
use captain_core::domains::verdicts::RecordVerdictParams;
use captain_core::{
    AskKind, AskListParams, AskState, Run, RunRole, RunState, Task, Verdict, VerdictResult,
    VerdictStage,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod answers;
mod brief;
mod findings;
mod judge;
mod leader;
mod person;
mod record;
mod recovery;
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
use crate::domains::workspace_config;
use crate::events::Committed;
use crate::run_control::{RunChanged, StartRunRequest};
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
    /// The subtask a tree's leader judges (1.33.0); a verifier judges its own task.
    pub task_id: Option<String>,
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
    /// The event log's head when the check began: a worker turn after it means it worked meanwhile.
    seq: i64,
    /// Still starting the rest of the panel. Starts wait on each other (the start gate), so a fast
    /// verifier can answer before its peer exists; judging then would count one verdict as the
    /// panel's.
    starting: bool,
    /// A leader judging a subtask (Luke 12/21) that has started a turn since: its next idle is the
    /// end of that turn, the one that should have recorded the verdict.
    busy: HashSet<String>,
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
    /// A tree's live, idle leader judges a finished subtask instead of a fresh verifier (opt-in).
    leader_judges: bool,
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
        // Off unless set to 1: on 12/21 a leader judged a leaf for $0.17 against a fresh
        // verifier's $0.09-0.11, its context (77-119k) read again on every reply.
        let leader_judges = rt.config.var("CAPTAIN_LEADER_VERIFIES_LEAVES") == Some("1");
        let timeout = Duration::from_secs_f64(rt.config.seconds("CAPTAIN_VERIFY_TIMEOUT_S", 600.0));
        let model = verifier_model(&rt.config);
        let saved = InFlightFile::new(&rt.config.home);
        Arc::new(Self {
            rt,
            store,
            worktrees,
            asks,
            auto,
            leader_judges,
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
        let judge = self.leaf_judge(task)?;
        let runs = self
            .start_panel(&task.id, models, brief, false, judge)
            .await?;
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
        judge: Option<Run>,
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
                    seq: me.log_head(),
                    starting: true,
                    busy: HashSet::new(),
                })),
            );
            let mut started = Vec::new();
            started.extend(me.seat_leader(&task_id, id, judge, &brief).await?);
            let panel_models: &[String] = if started.is_empty() { &models } else { &[] };
            for m in panel_models {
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
        let judging = match run.role {
            RunRole::Verifier if ended => run.task_id.clone(),
            RunRole::Leader => self.judged_by(&run.id),
            _ => None,
        };
        let Some(task_id) = &judging else { return };
        // A headless verifier goes idle after its one turn, a judging leader after the turn the
        // check started. Without a verdict by then it never will.
        let panel = {
            let mut st = self.lock();
            match st.in_flight.get_mut(task_id) {
                Some(Flight::Panel(p)) if run.role == RunRole::Leader && !ended => {
                    p.busy.insert(run.id.clone());
                    None
                }
                Some(Flight::Panel(p))
                    if p.runs.contains(&run.id)
                        && !p.verdicts.contains_key(&run.id)
                        && !p.silent.contains(&run.id)
                        && (run.role == RunRole::Verifier
                            || p.busy.contains(&run.id)
                            || run.state.is_terminal()) =>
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
            if self.worker_still_working(task_id, &flight).await? {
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
            self.start_panel(task_id, flight.models, flight.brief, true, None)
                .await?;
            return Ok(());
        }
        if !flight.silent.is_empty() && !flight.retried {
            // Haiku sometimes ends its turn without the one command that matters; once more, fresh.
            tracing::warn!(
                task = task_id,
                "verifier ended without a verdict; starting it again"
            );
            self.start_panel(task_id, flight.models, flight.brief, true, None)
                .await?;
            return Ok(());
        }
        self.judged(task_id, &flight).await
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
mod tests;
