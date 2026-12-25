//! Starting a run: sandbox, trust, the start gate, the spawn.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use captain_adapters::role_prompt::{TaskLanguage, task_language};
use captain_adapters::{
    LaunchKind, LaunchPlan, Origin, Place, ReplyLanguage, SandboxSpec, SpawnSpec,
};
use captain_core::{Confidence, CreateRunParams, Run, RunRole, RunState, StartedParams};
use captain_protocol::{CaptainError, ErrorCode, Id, IdKind};
use tokio::sync::oneshot;

use super::super::policy::{
    with_follow_up_rules, with_looser_verifier, with_open_reads, with_role_rules, with_trial_rules,
    without_worker_limits,
};
use crate::domains::app_language::app_language;
use crate::domains::git::land::how_to_push;
use crate::domains::git::{CHINESE_DOCS_REPO, NOT_CHINESE_REPO, RepoWrites};
use crate::domains::run_tmp;
use crate::run_control::{STOPPED_EARLY, StartRunRequest};
use crate::supervisor::{self, StartResult};

use super::{
    BLOCKED_AT_TRUST, NeedsUser, Request, Restart, Runs, Tools, agent_role, conflict, lock,
    run_token, uuid_v4, validation,
};

/// A run whose row and launch plan are made and whose process is not started yet: `queued`, so
/// messages to it wait for its session.
pub(super) struct Prepared {
    pub run: Run,
    pub task_id: Option<String>,
    pub interactive: bool,
    session_ref: String,
    plan: LaunchPlan,
}

/// Marks a task as being prepared until dropped, also when its request is.
pub(super) struct Preparing<'a> {
    runs: &'a Runs,
    task: String,
}

impl<'a> Preparing<'a> {
    pub(super) fn new(runs: &'a Runs, task: String) -> Self {
        lock(&runs.st).preparing.push(task.clone());
        Self { runs, task }
    }
}

impl Drop for Preparing<'_> {
    fn drop(&mut self) {
        let mut st = lock(&self.runs.st);
        if let Some(i) = st.preparing.iter().position(|t| *t == self.task) {
            st.preparing.swap_remove(i);
        }
    }
}

impl Runs {
    pub fn is_preparing(&self, task_id: &str) -> bool {
        lock(&self.st).preparing.iter().any(|t| t == task_id)
    }

    // ---- start -------------------------------------------------------------------------------

    /// `trial`: a trial variant (§21.2) reaches nothing outside its worktree, so it gets no
    /// push directory and no SSH agent even as a worker.
    async fn sandbox_for(&self, cwd: &str, role: RunRole, trial: bool) -> Option<SandboxSpec> {
        let sb = self.opts.sandbox.as_ref()?;
        let wt = self.worktrees.as_ref();
        let plain = wt.is_some_and(|w| w.is_plain_path(Path::new(cwd)));
        let git_common_dir = match wt {
            Some(w) if !plain => w.common_dir(Path::new(cwd)).await,
            _ => None,
        };
        // Only workers push and fetch (Luke 12/17: a worker fixing a conflict could not fetch).
        let worker = role == RunRole::Worker && !trial;
        let ssh = worker
            .then(|| self.opts.host_env.get("SSH_AUTH_SOCK").cloned())
            .flatten()
            .filter(|s| !s.is_empty());
        let push_dir = match wt {
            Some(w) if worker && !plain => w.local_origin_dir(Path::new(cwd)).await,
            _ => None,
        };
        Some(SandboxSpec {
            captain_home: self.opts.home.display().to_string(),
            socket_path: self.opts.socket_path.display().to_string(),
            user_home: sb.user_home.clone(),
            claude_config_dir: self
                .opts
                .host_env
                .get("CLAUDE_CONFIG_DIR")
                .filter(|d| !d.is_empty())
                .cloned(),
            git_common_dir,
            push_dirs: push_dir.map(|d| vec![d]),
            allowed_domains: sb.allowed_domains.clone(),
            secret_files: None,
            allow_escape: None,
            auto_allow: None,
            read_only_dirs: None,
            allow_local_binding: None,
            ssh_agent_socket: ssh,
            confine: None,
            tmp_dir: None,
        })
    }

    /// The directories whose trust the daemon may write: the ones it made.
    pub(super) fn owned_dirs(&self) -> supervisor::trust::OwnedDirs {
        supervisor::trust::OwnedDirs {
            worktrees: self.opts.worktrees_dir.clone(),
            artifacts: self.worktrees.as_ref().map(|w| w.artifacts_dir()),
        }
    }

    /// Claude would stop at its trust dialog in `dir` (TS `Supervisor.trustBlocked`): untrusted,
    /// and not a directory Captain made itself, whose trust the daemon may write.
    pub async fn trust_blocked(&self, dir: &str) -> bool {
        use supervisor::trust::{GrantOptions, TrustState, claude_trust, grant_claude_trust};
        let Some(home) = self.opts.claude_config_home() else {
            return false;
        };
        let dir = dir.to_owned();
        let owned = self.owned_dirs();
        let backup_dir = self.opts.backups_dir.clone();
        tokio::task::spawn_blocking(move || {
            if claude_trust(&dir, &home) != TrustState::Untrusted {
                return false;
            }
            if !owned.contains(Path::new(&dir)) {
                return true;
            }
            grant_claude_trust(
                std::slice::from_ref(&dir),
                &GrantOptions {
                    home: home.clone(),
                    backup_dir,
                },
            );
            claude_trust(&dir, &home) == TrustState::Untrusted
        })
        .await
        .unwrap_or(false)
    }

    /// The person said yes to trusting `dir` for Claude (Captain's workspace card, #393): write
    /// it, whoever owns the directory. True once Claude's config has it.
    pub async fn grant_person_trust(&self, dir: &str) -> bool {
        use supervisor::trust::{GrantOptions, TrustState, claude_trust, grant_claude_trust};
        let Some(home) = self.opts.claude_config_home() else {
            return false;
        };
        let dir = dir.to_owned();
        let backup_dir = self.opts.backups_dir.clone();
        tokio::task::spawn_blocking(move || {
            let opts = GrantOptions {
                home: home.clone(),
                backup_dir,
            };
            grant_claude_trust(std::slice::from_ref(&dir), &opts);
            claude_trust(&dir, &home) != TrustState::Untrusted
        })
        .await
        .unwrap_or(false)
    }

    /// MCP servers that reach agents through the daemon (the connectors domain's proxy).
    pub fn plug_mcp_servers(&self, source: Arc<dyn super::agent_setup::McpServerSource>) {
        let _ = self.mcp_proxy.set(source);
    }

    /// The person has words in `run`'s own terminal that they have not sent.
    #[must_use]
    pub fn has_unsent_words(&self, run: &Run) -> bool {
        let Ok(adapter) = self.adapter(&run.adapter) else {
            return false;
        };
        self.sup
            .probe(&run.id)
            .is_some_and(|s| adapter.box_has_text(&s))
    }

    /// The connectors a run of `role` started now would get, each with the tools it may use
    /// beyond reading.
    #[must_use]
    pub fn connector_tools(&self, role: RunRole) -> Tools {
        let Some(source) = self.mcp_proxy.get() else {
            return BTreeMap::new();
        };
        let names: Vec<String> = source.servers_for(role, "").keys().cloned().collect();
        let mut tools = source.auto_approve_for(&names);
        for name in names {
            tools.entry(name).or_default();
        }
        tools
    }

    pub async fn start_run(&self, req: StartRunRequest, actor: &str) -> Result<Run, CaptainError> {
        self.start_run_as(req, actor, None).await
    }

    /// `restart`: this start repeats one that stopped at the trust dialog (#173); the run it
    /// replaces becomes the new run's resumedFrom, so the chains that follow resumedFrom follow it.
    /// `words`: a message its first prompt carries, whose it is; kept until the agent has it.
    pub(super) async fn start_run_as(
        &self,
        mut req: StartRunRequest,
        actor: &str,
        restart: Option<Restart>,
    ) -> Result<Run, CaptainError> {
        if req.role != RunRole::Captain {
            lock(&self.start_again).started(std::time::Instant::now());
        }
        // `words` and a restart have the held messages in them already.
        let left = if req.words.is_none() && restart.is_none() {
            self.add_held(&mut req)
        } else {
            Vec::new()
        };
        // Captain itself is started for a message the person just wrote.
        let patient = actor == "system" && req.role != RunRole::Captain;
        let p = {
            let _on = req.task_id.clone().map(|t| Preparing::new(self, t));
            self.prepare(req, actor, restart).await?
        };
        // Captain in its terminal skips the gate (V2-RUST §5): the person waits on it, and its cwd
        // is the workspace, not a worktree whose trust another start is writing.
        if !(p.run.role == RunRole::Captain && p.interactive) {
            self.enter_gate(&p.run.id).await;
        }
        let id = p.run.id.clone();
        let launched = self.launch(p, patient).await;
        if launched.is_err() {
            self.hand_back_unstarted(&id);
        } else {
            for run in &left {
                self.held_passed_on(run);
            }
        }
        launched
    }

    /// A run could not start: what was sent to it meanwhile goes to Captain. Not when the daemon
    /// is stopping, since the next one starts the run and gives it that; Captain's own are read from
    /// its directory by its domain.
    pub(super) fn hand_back_unstarted(&self, id: &str) {
        let captain = self.get(id).is_ok_and(|r| r.role == RunRole::Captain);
        if !captain && !self.rt.shutdown.is_cancelled() {
            self.hand_back(id, self.take_queued(id));
        }
    }

    /// Everything of a start up to its process.
    #[allow(clippy::too_many_lines)]
    pub(super) async fn prepare(
        &self,
        req: StartRunRequest,
        actor: &str,
        restart: Option<Restart>,
    ) -> Result<Prepared, CaptainError> {
        let tries = restart.as_ref().map_or(1, |r| r.tries);
        let adapter_id = req
            .adapter
            .clone()
            .unwrap_or_else(|| "claude-code".to_owned());
        let adapter = self
            .adapters
            .get(&adapter_id)
            .cloned()
            .ok_or_else(|| validation(format!("unknown adapter {adapter_id}")))?;

        let halted = self.halted_above(&req)?;
        let mut session_ref = uuid_v4();
        let mut cwd = req.cwd.clone();
        if let Some(resume) = &req.resume {
            let prev = self.get(&resume.from)?;
            let Some(s) = prev.session_ref.clone() else {
                return Err(CaptainError::new(
                    ErrorCode::NotFound,
                    format!("run {} has no session to resume", prev.id),
                ));
            };
            // One process per session: the previous run must be over before it is reopened.
            if prev.state.is_live() {
                return Err(conflict(format!("run {} is still live", prev.id)));
            }
            session_ref = s;
            // Claude keeps sessions per project directory: a resume only finds it from there.
            if cwd.is_none() {
                cwd = Some(prev.cwd);
            }
        }
        // The worktree comes first, so a failed `git worktree add` leaves no run row behind.
        if cwd.is_none()
            && let (Some(task), Some(w)) = (&req.task_id, &self.worktrees)
        {
            cwd = Some(w.place(task).await?.path().to_owned());
        }
        let cwd = cwd.ok_or_else(|| validation("a run without a task needs a cwd"))?;

        let sandbox = self.sandbox_for(&cwd, req.role, req.trial.is_some()).await;
        let token = run_token();
        let id = Id::new(IdKind::Run).as_str().to_owned();
        let run_dir = self.sup.run_dir(&id);
        // Before the run is recorded: a daemon that died between the two left an agent that went on and
        // never heard that its task was open again (exploratory round 123, 12/25).
        if let Some((text, origin)) = &req.words {
            self.opens_with(&id, text, *origin);
        }
        let made = self.create(
            &CreateRunParams {
                task_id: req.task_id.clone(),
                role: req.role,
                purpose: req.purpose,
                adapter: adapter_id.clone(),
                model: req.model.clone(),
                effort: req.effort.clone(),
                cwd: cwd.clone(),
                session_ref: Some(session_ref.clone()),
                resumed_from: req
                    .resume
                    .as_ref()
                    .map(|r| r.from.clone())
                    .or_else(|| restart.as_ref().map(|r| r.of.clone())),
                run_token: token.clone(),
                // In the run's own directory, so deleting the task can remove it (§5.9).
                log_path: run_dir.join("output.log").display().to_string(),
                id: Some(id.clone()),
                trial: req.trial.clone(),
            },
            actor,
            halted.as_ref(),
        );
        if made.is_err() {
            self.never_opened(&id);
        }
        let rec = made?;
        if req.follow_up {
            lock(&self.st).follow_ups.insert(id.clone());
        }
        // Messages the run that hit the trust dialog never got wait in this run's queue from
        // birth, so its SessionStart delivers them (Mac mini, full suite, #173).
        if let Some(r) = &restart
            && !r.carry.is_empty()
        {
            self.queue(&id, r.carry.clone());
        }

        // Before its config is written: one signed in meanwhile is then new to the next message.
        let tools = self.connector_tools(req.role);
        lock(&self.st).tools.insert(id.clone(), tools);
        let plain_place = match (&req.task_id, &self.worktrees) {
            (Some(t), Some(w)) => w.is_plain(t).unwrap_or(false),
            _ => false,
        };
        // Read at each start, so also reported here: the file may have been broken since the daemon's.
        let agent_config = super::agent_setup::AgentConfig::load(&self.opts.home);
        for e in &agent_config.errors {
            tracing::warn!(run = %id, error = e, "config.json has problems");
        }
        let mut captain_env = BTreeMap::from([
            ("CAPTAIN_RUN_ID".to_owned(), id.clone()),
            ("CAPTAIN_RUN_TOKEN".to_owned(), token.clone()),
            (
                "CAPTAIN_SOCK".to_owned(),
                self.opts.socket_path.display().to_string(),
            ),
            (
                "CAPTAIN_HOME".to_owned(),
                self.opts.home.display().to_string(),
            ),
        ]);
        if let Some(t) = &req.task_id {
            captain_env.insert("CAPTAIN_TASK_ID".into(), t.clone());
        }
        // The contract test records hook payloads from real Claude; the env allowlist drops it.
        if self
            .opts
            .host_env
            .get("CAPTAIN_RECORD_FIXTURES")
            .is_some_and(|v| v == "1")
        {
            captain_env.insert("CAPTAIN_RECORD_FIXTURES".into(), "1".into());
        }
        let mut spec = SpawnSpec {
            run_id: id.clone(),
            role: agent_role(req.role),
            brief: req.brief.clone(),
            model: req.model.clone(),
            effort: req.effort.clone(),
            cwd: cwd.clone(),
            place: plain_place.then_some(Place::Plain),
            resume: req.resume.as_ref().map(|r| captain_adapters::Resume {
                note: r.note.clone(),
            }),
            interactive: if req.headless {
                Some(false)
            } else {
                req.interactive.then_some(true)
            },
            policy: super::agent_setup::apply(
                {
                    let p = with_role_rules(req.role, req.policy.clone());
                    if req.trial.is_some() {
                        with_trial_rules(p)
                    } else {
                        p
                    }
                },
                &agent_config,
                &self.opts.home,
                req.role,
                &token,
                self.mcp_proxy.get(),
                req.trial.is_some(),
            ),
            cap_path: self.opts.cap_path.clone(),
            sandbox,
            run_dir: run_dir.display().to_string(),
            tmp_dir: self.own_tmp(&id, req.resume.as_ref().map(|r| r.from.as_str())),
            session_ref: session_ref.clone(),
            host_env: self.opts.host_env.clone(),
            captain_env,
            agent_path: self.opts.agent_path.clone(),
        };
        let tmp = spec.tmp_dir.as_deref().map(Path::new);
        if let Some(dir) = tmp.and_then(run_tmp::of_commands) {
            spec.host_env
                .insert("TMPDIR".into(), dir.display().to_string());
        }
        if req.follow_up {
            spec.policy = with_follow_up_rules(spec.policy);
        } else if req.role == RunRole::Captain {
            // Its Bash runs `capi` and quick looks only (`capi hook PreToolUse --plain-bash`):
            // hosts and sign-ins would give it nothing.
        } else if req.role == RunRole::Leader {
            if let Some(confine) = agent_config.reader_confine(&spec.policy) {
                spec.policy = with_open_reads(spec.policy, confine);
            }
        } else if let Some(confine) = agent_config.worker_confine(&spec.policy) {
            spec.policy = if req.role == RunRole::Verifier {
                with_looser_verifier(spec.policy, confine)
            } else {
                without_worker_limits(spec.policy, confine)
            };
        }
        if spec.policy.confine.is_some() {
            lock(&self.st).own_code_free.insert(id.clone());
        }
        if spec.policy.confine.is_some() && spec.sandbox.is_some() {
            lock(&self.st).asks_only_here.insert(id.clone());
            if req.role == RunRole::Worker {
                self.start_gpg_agent().await;
            }
        }
        if spec.policy.reply_language.is_none() {
            spec.policy.reply_language = app_language(&self.opts.home);
        }
        let writes_chinese = spec.policy.reply_language == Some(ReplyLanguage::Zh)
            || task_language(&req.brief) == TaskLanguage::Zh;
        // Dogfood #305: a Chinese brief leaked into an English repository's commits and comments.
        if req.role == RunRole::Worker
            && !plain_place
            && writes_chinese
            && let (Some(t), Some(w)) = (&req.task_id, &self.worktrees)
            && let Some(text) = match w.repo_writes(t).await {
                Some(RepoWrites::NoChinese) => Some(NOT_CHINESE_REPO),
                Some(RepoWrites::ChineseDocs) => Some(CHINESE_DOCS_REPO),
                Some(RepoWrites::Chinese) | None => None,
            }
        {
            let p = &mut spec.policy.append_prompt;
            *p = Some(
                p.take()
                    .map_or_else(|| text.to_owned(), |a| format!("{a}\n\n{text}")),
            );
        }
        // How to push depends on whether there is anywhere to push to.
        if matches!(req.role, RunRole::Worker | RunRole::Leader)
            && !plain_place
            && let (Some(t), Some(w)) = (&req.task_id, &self.worktrees)
            && let Ok(repo) = w.repo_for(Some(t)).await
        {
            let repo = std::path::Path::new(&repo);
            let mut text = how_to_push(w, repo, &w.branch_of(t), req.role == RunRole::Leader).await;
            // A trial's variants all start from the same commit.
            if req.trial.is_none() {
                let missing = [
                    w.work_not_here(repo, t).await,
                    w.persons_commits(repo, t).await,
                ];
                for missing in missing.into_iter().flatten() {
                    text = format!("{text}\n\n{missing}");
                }
            }
            let p = &mut spec.policy.append_prompt;
            *p = Some(
                p.take()
                    .map_or_else(|| text.clone(), |a| format!("{a}\n\n{text}")),
            );
        }
        let plan = match adapter.plan(&spec) {
            Ok(p) => p,
            Err(e) => {
                self.transition(
                    &id,
                    RunState::Killed,
                    Confidence::Certain,
                    "spawn_failed",
                    None,
                );
                return Err(validation(e.to_string()));
            }
        };
        {
            let mut st = lock(&self.st);
            st.plans.insert(id.clone(), plan.clone());
            if req.role == RunRole::Captain {
                let note = req.resume.as_ref().and_then(|r| r.note.as_deref());
                st.written
                    .given(&id, Origin::System, note.unwrap_or(&req.brief));
            }
            if req.resume.is_none() {
                st.requests.insert(
                    id.clone(),
                    Request {
                        req: req.clone(),
                        tries,
                        new_model: false,
                    },
                );
            }
        }

        self.note_config_dir(&plan.env);
        if let Some(r) = &req.resume {
            self.bring_session(adapter.as_ref(), &r.from, &plan.env, &cwd, &session_ref)
                .await;
        }

        Ok(Prepared {
            run: rec.run,
            task_id: req.task_id,
            interactive: req.interactive,
            session_ref,
            plan,
        })
    }

    /// The process of a prepared run, once it holds the start gate. `patient`: nobody waits for it.
    pub(super) async fn launch(&self, p: Prepared, patient: bool) -> Result<Run, CaptainError> {
        let Prepared {
            run,
            task_id,
            session_ref,
            plan,
            ..
        } = p;
        let id = run.id.clone();
        if let Some(task) = &task_id {
            self.trust_tree(task, &plan).await;
        }
        // It waited for its turn to start, and someone stopped it or archived its task meanwhile:
        // its directory may be gone (D16).
        // Its row may be gone too, with a deleted task: the gate must still open, or every other
        // start waits it out (15 s, exploratory test 12/23).
        if self.get(&id).map_or(true, |r| r.state != RunState::Queued) {
            return Err(self.stopped_early(&id));
        }
        let mut result = self.sup.start(&id, &plan).await;
        if result.is_err() && patient && self.await_program(&run, &plan).await {
            if self.get(&id)?.state != RunState::Queued {
                self.started(&id, false);
                return Err(self.stopped_early(&id));
            }
            result = self.sup.start(&id, &plan).await;
        }
        let result = match result {
            Ok(r) => {
                // Captain's terminal takes the person's keys as they come (no take-over):
                // agent messages then wait only while a line is half typed.
                if run.role == RunRole::Captain && plan.kind == LaunchKind::Pty {
                    self.sup.set_direct_input(&id, true);
                }
                r
            }
            // The row stays queued, for the next daemon.
            Err(e) if self.rt.shutdown.is_cancelled() => {
                self.started(&id, false);
                return Err(e);
            }
            Err(e) => {
                self.started(&id, false);
                // No process was ever created. queued → killed is the only way out of `queued`;
                // without it every restart would "interrupt" the row.
                self.transition(
                    &id,
                    RunState::Killed,
                    Confidence::Certain,
                    "spawn_failed",
                    None,
                );
                lock(&self.st).plans.remove(&id);
                return Err(e);
            }
        };
        let (pid, pid_start) = match result {
            StartResult::Started { pid, pid_start } => {
                self.program_ran(&plan.file);
                (pid, pid_start)
            }
            StartResult::WorkspaceTrust { path } => {
                self.started(&id, false);
                // Never answered by keystroke. Trust is written only for Captain's own worktrees
                // (Luke, 12/14); any other directory is the person's call (spike §8).
                self.touch(&id, Some(BLOCKED_AT_TRUST.into()), None);
                // Captain's own card is the workspace trust card, which takes "trust" as an
                // answer and starts Captain again (`captain/service/trust_ask.rs`). This one
                // could not: answering it restarted Captain behind Captain's back, still
                // untrusted, and left a fresh card each time.
                if run.role == RunRole::Captain {
                    return self.get(&id);
                }
                self.needs_user(
                    &run,
                    NeedsUser::WorkspaceTrust,
                    format!(
                        "Claude has not been trusted in {path}. Open `claude` there once and choose \"Yes, I trust this folder\", then start the run again."
                    ),
                    None,
                );
                return self.get(&id);
            }
        };
        let started = match self.store.command_as("system", |c, ctx| {
            c.run_started(
                ctx,
                &StartedParams {
                    id: id.clone(),
                    pid: i64::from(pid),
                    // pty and detached children lead their own session and group.
                    pgid: i64::from(pid),
                    sid: i64::from(pid),
                    pid_start,
                    daemon_epoch: i64::try_from(self.rt.epoch()).unwrap_or(0),
                    session_ref: Some(session_ref),
                },
            )
        }) {
            Ok(s) => s,
            Err(e) => return Err(self.end_unwanted(&id, e).await),
        };
        self.changed(&started.run);
        let early = lock(&self.st).early_exits.remove(&id);
        if let Some(info) = early {
            lock(&self.st).early_states.remove(&id);
            self.on_exited(&id, info);
            return self.get(&id);
        }
        self.apply_early(&id);
        // Output that arrived while the row was still `queued` was not probed; look once now.
        self.on_screen_changed(&id);
        // stdin of a stream-json session takes messages at once; no need to wait.
        if plan.kind == LaunchKind::Headless {
            self.spawn_flush(&id);
        }
        self.get(&id)
    }

    /// The run was stopped while its process was being spawned: its row can't go on, so the
    /// process must not either. It would work on unseen, its cost uncounted.
    async fn end_unwanted(&self, id: &str, why: CaptainError) -> CaptainError {
        let force = supervisor::StopOptions {
            force: true,
            ..supervisor::StopOptions::default()
        };
        self.sup.stop(id, force).await;
        if self.get(id).is_ok_and(|r| r.state.is_terminal()) {
            return self.stopped_early(id);
        }
        self.transition(
            id,
            RunState::Killed,
            Confidence::Certain,
            "spawn_failed",
            None,
        );
        self.never_launched(id);
        why
    }

    fn stopped_early(&self, id: &str) -> CaptainError {
        self.never_launched(id);
        conflict(format!("run {id} was stopped before it started"))
            .with_data(serde_json::json!({ STOPPED_EARLY: true }))
    }

    /// A run that gets no process: the next in the queue may go, and nothing of it is kept.
    fn never_launched(&self, id: &str) {
        self.started(id, false);
        let mut st = lock(&self.st);
        st.plans.remove(id);
        st.requests.remove(id);
        st.written.forget(id);
        st.queued.remove(id);
        st.unread.remove(id);
        self.save_unread(&st, id);
        st.early_exits.remove(id);
        st.early_states.remove(id);
    }

    /// Wait for the previous start, then hold the gate until this run is done starting.
    pub(super) async fn enter_gate(&self, run_id: &str) {
        let Ok(permit) = Arc::clone(&self.gate).acquire_owned().await else {
            return;
        };
        let (tx, rx) = oneshot::channel::<bool>();
        lock(&self.st).starting.insert(run_id.to_owned(), tx);
        let gate = self.opts.start_gate;
        let settle = self.opts.start_settle;
        tokio::spawn(async move {
            tokio::select! {
                r = rx => {
                    if r == Ok(true) && !settle.is_zero() {
                        tokio::time::sleep(settle).await;
                    }
                }
                () = tokio::time::sleep(gate) => {}
            }
            drop(permit);
        });
    }

    /// The run's agent is done starting (or never will): the next spawn may go. After a
    /// `SessionStart` (`settle`) only once the settle pause has passed, since claude may still
    /// write its config then (12/17: the leader's stale copy replaced the worker's trust).
    pub(super) fn started(&self, run_id: &str, settle: bool) {
        if let Some(tx) = lock(&self.st).starting.remove(run_id) {
            let _ = tx.send(settle);
        }
    }

    /// Trust every directory of the task's tree in one write, right before the spawn (§8.2), so
    /// the tree's first agent starts with all its workers' entries already in ~/.claude.json.
    async fn trust_tree(&self, task_id: &str, plan: &LaunchPlan) {
        // Only a claude in a terminal shows the dialog, and only its plan has the precondition.
        if plan.preconditions.is_empty() {
            return;
        }
        let (Some(w), Some(home)) = (&self.worktrees, self.opts.claude_config_home()) else {
            return;
        };
        let dirs = match w.tree_dirs(task_id) {
            Ok(d) => d,
            Err(e) => {
                tracing::warn!(task_id, error = %e, "tree trust not written");
                return;
            }
        };
        let owned = self.owned_dirs();
        let backup_dir = self.opts.backups_dir.clone();
        let _ = tokio::task::spawn_blocking(move || {
            use supervisor::trust::{GrantOptions, TrustState, claude_trust, grant_claude_trust};
            // As the precondition: only a definite "untrusted" is written.
            let missing: Vec<String> = dirs
                .into_iter()
                .filter(|d| owned.contains(Path::new(d)))
                .filter(|d| claude_trust(d, &home) == TrustState::Untrusted)
                .collect();
            if !missing.is_empty() {
                grant_claude_trust(&missing, &GrantOptions { home, backup_dir });
            }
        })
        .await;
    }
}
