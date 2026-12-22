//! Captain as a long-lived run (§11, TS `domains/captain/service.ts`): starts on the first
//! message, resumes its session after a restart, tags every input with its origin and files
//! Captain's output under the turn that caused it. Talks to processes only through [`Runs`].
//!
//! Bus messages arrive on the store's lock or on the supervisor's threads, so listeners only queue
//! them; one task works through the queue in order.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use captain_adapters::{PermissionMode, ReplyLanguage, RunPolicy};
use captain_core::domains::asks::DismissParams;
use captain_core::{
    AddMessageParams, AskKind, AskListParams, AskState, CaptainHistoryParams, CaptainMessage,
    CaptainMessageKind, CheckpointParams, Origin, Page, Run, RunPurpose, RunRole, RunState,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

mod answers;
mod crashed;
mod digest_note;
mod made;
mod recall;
mod structure;
mod style_note;
mod trust_ask;
mod unanswered;

use super::chat::{Chat, ChatRow, Pending, wire_text};
use super::checkpoint::{build_digest, prime_text, write_checkpoint_files};
use super::news::{quiet_tree, routine_end, task_news};
use super::prompt_rev::{captain_prompt, prompt_hash, read_seen, update_note, write_seen};
use super::skills::{ensure_task_sizing_skill, task_sizing_block};
use crate::bus::Subscription;
use crate::clock::ms_from_iso;
use crate::config::DaemonConfig;
use crate::domains::policies::reply_style::Language;
use crate::domains::policies::service::captain_reply_language;
use crate::domains::runs::policy::DANGEROUS_BASH;
use crate::domains::runs::{Runs, ended_for_restart};
use crate::events::{Committed, PublishedEvent};
use crate::run_control::{
    AgentEventMsg, Resume, SendOutcome, StartRunRequest, StopOptions, git_writes, short_id,
};
use crate::runtime::Runtime;
use crate::store::Store;

/// Bytes of a run log the raw view reads from the end; older lines are reported as truncated.
const RAW_TAIL_BYTES: u64 = 4 * 1024 * 1024;

/// "Coordinate, don't implement" as a guard against mistakes (§11): only read tools exist, and
/// Bash runs without asking only for `capi` and a few read-only commands. dontAsk refuses the rest
/// instead of showing a dialog nobody would see. Its workspace and git directory are read-only,
/// and git writes, PR changes and the dangerous list are refused: code and PRs are a worker's.
#[must_use]
pub fn captain_policy() -> RunPolicy {
    let mut deny: Vec<String> = DANGEROUS_BASH.iter().map(|s| (*s).to_owned()).collect();
    deny.extend(git_writes());
    deny.extend(
        [
            "create", "edit", "ready", "close", "reopen", "comment", "review",
        ]
        .iter()
        .map(|c| format!("Bash(gh pr {c}*)")),
    );
    RunPolicy {
        allowed_tools: Some(owned(&["Bash", "Read", "Grep", "Glob"])),
        allow_rules: Some(owned(&[
            "Read",
            "Grep",
            "Glob",
            "Bash(capi:*)",
            "Bash(git status:*)",
            "Bash(git log:*)",
            "Bash(ls:*)",
        ])),
        deny_rules: Some(deny),
        permission_mode: Some(PermissionMode::DontAsk),
        read_only_cwd: Some(true),
        no_user_mcp: Some(true),
        ..RunPolicy::default()
    }
}

fn owned(xs: &[&str]) -> Vec<String> {
    xs.iter().map(|s| (*s).to_owned()).collect()
}

/// Where Captain may write: drafts of long text (plan prose, comments) that capi reads from a file.
#[must_use]
pub fn drafts_dir(home: &Path) -> PathBuf {
    home.join("captain").join("drafts")
}

/// Plan prose holds code fences and `$`, which dontAsk refuses in any Bash command line (Mac mini
/// 12/17), so Captain may use the Write tool in its drafts directory only. The allow rules are
/// enough under dontAsk; under auto, edits in the workspace need no approval, so a hook refuses
/// every write outside the drafts.
fn with_drafts(mut p: RunPolicy, dir: &Path) -> RunPolicy {
    p.writes_only_in = Some(dir.display().to_string());
    if let Some(t) = p.allowed_tools.as_mut() {
        t.push("Write".to_owned());
    }
    if let Some(r) = p.allow_rules.as_mut() {
        let d = dir.display();
        r.push(format!("Write(/{d}/**)"));
        r.push(format!("Edit(/{d}/**)"));
    }
    p
}

fn drafts_pointer(dir: &Path) -> String {
    format!(
        "For long text (plan prose, a long comment reply), write a file in {} with the Write tool (the only place you may write) and pass it with --prose-file / --body-file; never put code fences or $ in a Bash command line.",
        dir.display()
    )
}

/// Haiku Captain wrote 5 of 7 notes between commands in English to a person writing Chinese, with
/// the rule in its system prompt (Mac mini 12/17, #201). The person's own message carries it again.
#[must_use]
pub fn language_nudge(text: &str) -> Option<&'static str> {
    let han = text.chars().filter(|c| is_han(*c)).take(2).count();
    (han >= 2).then_some(
        "(Captain: write every line of this turn in Chinese, the short notes between commands too. 这一轮所有文字都用中文。)",
    )
}

fn is_han(c: char) -> bool {
    matches!(u32::from(c),
        0x2E80..=0x2FDF | 0x3005 | 0x3007 | 0x3021..=0x3029 | 0x3038..=0x303B | 0x3400..=0x4DBF
        | 0x4E00..=0x9FFF | 0xF900..=0xFAFF | 0x20000..=0x323AF)
}

/// Captain's knobs, the TS variables (`CAPTAIN_CHECKPOINT_EVERY_MIN` …).
#[derive(Debug, Clone)]
pub struct CaptainOptions {
    pub home: PathBuf,
    pub workspace: String,
    pub model: String,
    /// Written at shutdown so the next daemon resumes Captain (`captain-resume.json`).
    pub state_file: PathBuf,
    pub checkpoint_every_ms: i64,
    pub checkpoint_at_ctx_pct: f64,
    /// Captain's questions to the person close unanswered after this.
    pub ask_ttl_ms: i64,
    /// The scheduler starts approved trees' leaders and workers.
    pub scheduler_on: bool,
    pub tick: Duration,
    /// Captain runs as interactive Claude in a pty from the start (V2-RUST §5): messages reach
    /// its terminal through the inbox, rotation is `/exit` + a primed fresh session. Off: the TS
    /// behaviour, a headless dock run with a terminal switch. `CAPTAIN_CAPTAIN_TERMINAL`, on
    /// unless `=0` (off in test mode unless `=1`, so the dock cases keep their spec).
    pub terminal_default: bool,
}

impl CaptainOptions {
    #[must_use]
    #[allow(clippy::cast_possible_truncation)]
    pub fn from_config(cfg: &DaemonConfig) -> Self {
        let tick = cfg
            .test_ms("CAPTAIN_TEST_CAPTAIN_TICK_MS")
            .unwrap_or(60_000)
            .max(1);
        Self {
            home: cfg.home.clone(),
            workspace: crate::domains::workspace_config::workspace(cfg)
                .display()
                .to_string(),
            model: cfg.captain_model.clone(),
            state_file: cfg.home.join("captain-resume.json"),
            checkpoint_every_ms: (cfg.seconds("CAPTAIN_CHECKPOINT_EVERY_MIN", 120.0) * 60_000.0)
                as i64,
            checkpoint_at_ctx_pct: cfg
                .seconds("CAPTAIN_CHECKPOINT_AT_CTX_PCT", 70.0)
                .min(100.0),
            ask_ttl_ms: (cfg.seconds("CAPTAIN_ASK_TTL_H", 72.0) * 3_600_000.0) as i64,
            scheduler_on: cfg.flag("CAPTAIN_SCHEDULER"),
            tick: Duration::from_millis(tick),
            terminal_default: cfg.flag("CAPTAIN_CAPTAIN_TERMINAL"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    Off,
    Headless,
    Terminal,
}

#[derive(Debug)]
struct State {
    run_id: Option<String>,
    mode: Mode,
    chat: Chat,
    /// `<session>|<hash>`: the task list digest that Captain session was given last.
    digest_seen: String,
    /// Agent and system input that arrived while the person had Captain in a terminal.
    backlog: Vec<Pending>,
    /// Between stopping one Captain process and starting the next (dock ⇄ terminal).
    switching: bool,
    /// Runs stopped for a switch or a rotation: their end is not Captain stopping.
    switched_out: HashSet<String>,
    /// The daemon is shutting down: nothing more is delivered or restarted.
    shutting_down: bool,
    /// The current run got `SessionStart`: Claude opened its session (a failed resume never does).
    session_up: bool,
    /// The first message the current run was launched with, to retry it on a fresh session.
    launch_brief: String,
    /// Crashes since a turn last ended (`crashed`).
    crashes: u8,
    /// `(session, hash, note)`: a resumed session whose instructions are older than the current
    /// ones; its next input carries the note (`prompt_rev`).
    prompt_pending: Option<(String, String, String)>,
    /// A session `--resume` could not open; the next launch starts fresh instead.
    bad_session: Option<String>,
    /// A Captain run that wrote a rotating checkpoint: replaced once its current turn ends.
    rotate_after: Option<String>,
    /// `run|checkpoint` already reminded, so one reminder per session and checkpoint.
    nudged: Option<String>,
    /// `(turn, note)`: what the daemon last added under a message of the person's. Taken back,
    /// the message takes the note with it, so the next one carries it again.
    last_note: Option<(String, String)>,
    /// `(run, note)` from the reply style check, for the person's next message (`style_note`).
    style_note: Option<(String, String)>,
}

enum Inbound {
    Agent(AgentEventMsg),
    Core(Arc<[PublishedEvent]>),
}

pub struct Captain {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    runs: Arc<Runs>,
    opts: CaptainOptions,
    st: Mutex<State>,
    /// One thing at a time: starting, switching and sending must not interleave.
    serial: tokio::sync::Mutex<()>,
    me: Weak<Self>,
    subs: Mutex<Vec<Subscription>>,
    tasks: Mutex<Vec<tokio::task::JoinHandle<()>>>,
}

impl std::fmt::Debug for Captain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Captain").finish_non_exhaustive()
    }
}

fn adapter_origin(o: Origin) -> captain_adapters::Origin {
    match o {
        Origin::User => captain_adapters::Origin::User,
        Origin::Agent => captain_adapters::Origin::Agent,
        Origin::System => captain_adapters::Origin::System,
        Origin::CaptainSay => captain_adapters::Origin::CaptainSay,
    }
}

fn core_origin(o: captain_adapters::Origin) -> Origin {
    match o {
        captain_adapters::Origin::User => Origin::User,
        captain_adapters::Origin::Agent => Origin::Agent,
        captain_adapters::Origin::System => Origin::System,
        captain_adapters::Origin::CaptainSay => Origin::CaptainSay,
    }
}

impl Captain {
    #[must_use]
    pub fn new(
        rt: Arc<Runtime>,
        store: Arc<Store>,
        runs: Arc<Runs>,
        opts: CaptainOptions,
    ) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            rt,
            store,
            runs,
            opts,
            st: Mutex::new(State {
                run_id: None,
                mode: Mode::Off,
                chat: Chat::default(),
                digest_seen: String::new(),
                backlog: Vec::new(),
                switching: false,
                switched_out: HashSet::new(),
                shutting_down: false,
                session_up: false,
                launch_brief: String::new(),
                crashes: 0,
                prompt_pending: None,
                bad_session: None,
                rotate_after: None,
                nudged: None,
                last_note: None,
                style_note: None,
            }),
            serial: tokio::sync::Mutex::new(()),
            me: me.clone(),
            subs: Mutex::new(Vec::new()),
            tasks: Mutex::new(Vec::new()),
        })
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        self.st.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Start listening to agent events and committed events. Call once, before the socket serves.
    pub fn listen(self: &Arc<Self>) {
        let (tx, mut rx) = mpsc::unbounded_channel::<Inbound>();
        let agent_tx = tx.clone();
        let a = self.rt.bus.on(move |m: &AgentEventMsg| {
            let _ = agent_tx.send(Inbound::Agent(m.clone()));
        });
        let c = self.rt.bus.on(move |m: &Committed| {
            let _ = tx.send(Inbound::Core(Arc::clone(&m.0)));
        });
        {
            let mut subs = self.subs.lock().unwrap_or_else(PoisonError::into_inner);
            subs.push(a);
            subs.push(c);
        }
        let me = Arc::downgrade(self);
        let handle = tokio::spawn(async move {
            while let Some(msg) = rx.recv().await {
                let Some(me) = me.upgrade() else { break };
                match msg {
                    Inbound::Agent(m) => me.on_agent_event(&m),
                    Inbound::Core(batch) => {
                        for e in batch.iter() {
                            me.on_core_event(e).await;
                        }
                    }
                }
            }
        });
        self.keep(handle);
    }

    fn keep(&self, h: tokio::task::JoinHandle<()>) {
        self.tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(h);
    }

    /// Stop listening and stop the timers.
    pub fn dispose(&self) {
        self.subs
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clear();
        for h in self
            .tasks
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .drain(..)
        {
            h.abort();
        }
    }

    fn live(&self) -> Option<Run> {
        let id = self.lock().run_id.clone()?;
        let run = self.runs.get(&id).ok()?;
        (run.state.is_live() || run.state == RunState::Queued).then_some(run)
    }

    fn mode(&self) -> Mode {
        self.lock().mode
    }

    /// Captain's own process may be replaced or written to by the daemon: a dock run, or the
    /// default terminal (not one the person opened in place of the dock).
    fn daemon_driven(&self) -> bool {
        self.opts.terminal_default || self.mode() == Mode::Headless
    }

    /// Input waits for the person to bring Captain back to the dock.
    fn held_for_person(&self) -> bool {
        !self.opts.terminal_default && self.mode() == Mode::Terminal && self.live().is_some()
    }

    fn now(&self) -> String {
        self.rt.clock.now_iso()
    }

    fn record(
        &self,
        run_id: &str,
        row: &ChatRow,
        actor: &str,
    ) -> Result<CaptainMessage, CaptainError> {
        let p = AddMessageParams {
            run_id: run_id.to_owned(),
            turn_id: row.turn_id.clone(),
            origin: row.origin,
            kind: row.kind,
            body: row.body.clone(),
            ok: row.ok,
        };
        self.store
            .command_as(actor, |c, ctx| c.captain_add_message(ctx, &p))
            .map(|r| r.message)
    }

    fn record_logged(&self, run_id: &str, row: &ChatRow) {
        if let Err(e) = self.record(run_id, row, "system") {
            tracing::warn!(run_id, error = %e, "dock row not recorded");
        }
    }

    fn note(&self, run_id: &str, body: &str) {
        let turn_id = self.lock().chat.say_turn();
        self.record_logged(
            run_id,
            &ChatRow {
                turn_id,
                origin: Origin::System,
                kind: CaptainMessageKind::Event,
                body: body.to_owned(),
                ok: None,
            },
        );
    }

    // ---- reads -------------------------------------------------------------------------------

    pub fn status(&self) -> Result<Value, CaptainError> {
        let run_id = self.lock().run_id.clone();
        let run = match run_id {
            Some(id) => Some(self.runs.get(&id)?),
            None => self.store.query(captain_core::Core::captain_latest_run)?,
        };
        let mode = if self.live().is_none() {
            Mode::Off
        } else {
            self.mode()
        };
        let last = self
            .store
            .query(captain_core::Core::captain_latest_checkpoint)?;
        Ok(json!({
            "run": run,
            "mode": mode,
            "pendingTurns": self.lock().chat.pending_turns(),
            "lastCheckpointAt": last.map(|c| c.created_at),
        }))
    }

    pub fn history(&self, p: &CaptainHistoryParams) -> Result<Page<CaptainMessage>, CaptainError> {
        self.store.query(|c| c.captain_history(p))
    }

    pub fn prime(&self) -> Result<Value, CaptainError> {
        let (latest, history) = self.store.query(|c| {
            Ok((
                c.captain_latest_checkpoint()?,
                c.captain_history(&CaptainHistoryParams {
                    cursor: None,
                    limit: Some(500),
                })?,
            ))
        })?;
        let from_person = history
            .items
            .iter()
            .rev()
            .find(|m| m.origin == Origin::User && m.kind == CaptainMessageKind::UserText)
            .map(|m| m.created_at.clone());
        Ok(json!({
            "text": prime_text(latest.as_ref(), from_person.as_deref()),
            "checkpointId": latest.map(|c| c.id),
        }))
    }

    /// `capi captain say`: Captain chose to tell the person something (§11).
    pub fn say(&self, caller_run: &str, text: &str) -> Result<Value, CaptainError> {
        let run = self.runs.get(caller_run)?;
        if run.role != RunRole::Captain {
            return Err(CaptainError::new(
                ErrorCode::Forbidden,
                "only Captain may say",
            ));
        }
        let turn_id = self.lock().chat.say_turn();
        let message = self.record(
            &run.id,
            &ChatRow {
                turn_id,
                origin: Origin::CaptainSay,
                kind: CaptainMessageKind::AssistantText,
                body: text.to_owned(),
                ok: None,
            },
            "captain",
        )?;
        Ok(json!({ "message": message }))
    }

    /// The raw stream-json events of a Captain run, from its log (the dock's escape hatch).
    pub async fn raw(
        &self,
        run_id: Option<&str>,
        limit: Option<usize>,
    ) -> Result<Value, CaptainError> {
        let current = self.lock().run_id.clone();
        let id = match run_id.map(str::to_owned).or(current) {
            Some(id) => Some(id),
            None => self
                .store
                .query(captain_core::Core::captain_latest_run)?
                .map(|r| r.id),
        };
        let Some(id) = id else {
            return Ok(json!({ "runId": null, "events": [], "truncated": false }));
        };
        let run = self.runs.get(&id)?;
        if run.role != RunRole::Captain {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                format!("{id} is not a Captain run"),
            ));
        }
        let path = self.runs.run_dir(&run.id).join("output.log");
        let Some((text, truncated)) = read_tail(&path, RAW_TAIL_BYTES).await else {
            return Ok(json!({ "runId": run.id, "events": [], "truncated": false }));
        };
        let mut lines: Vec<&str> = text.split('\n').collect();
        let offset = usize::from(truncated);
        if truncated && !lines.is_empty() {
            lines.remove(0); // probably cut in the middle
        }
        let mut events: Vec<Value> = Vec::new();
        for (i, line) in lines.iter().enumerate() {
            let t = line.trim();
            if !t.starts_with('{') {
                continue;
            }
            if let Ok(data) = serde_json::from_str::<Value>(t) {
                // Line numbers as TS counts them: after dropping the cut first line.
                let _ = offset;
                events.push(json!({ "line": i, "data": data }));
            }
        }
        let limit = limit.unwrap_or(500);
        let over = events.len() > limit;
        let events: Vec<Value> = events.split_off(events.len().saturating_sub(limit));
        Ok(json!({ "runId": run.id, "events": events, "truncated": truncated || over }))
    }

    // ---- checkpoints ---------------------------------------------------------------------------

    /// `capi captain checkpoint` (§11): store Captain's note with the daemon's digest, write the
    /// files, and (rotate, the default) replace the session once its current turn is over. Only a
    /// headless Captain rotates: a terminal belongs to the person.
    pub async fn checkpoint(
        &self,
        caller_run: Option<&str>,
        note: &str,
        rotate: Option<bool>,
    ) -> Result<Value, CaptainError> {
        let live = self.live();
        let now = self.now();
        let rotate = rotate.unwrap_or(true) && live.is_some() && self.daemon_driven();
        let digest = self.store.query(|c| build_digest(c, note, &now))?;
        let p = CheckpointParams {
            run_id: live.as_ref().map(|r| r.id.clone()),
            note: note.to_owned(),
            digest,
            rotate,
        };
        let actor = if caller_run.is_none() {
            "user"
        } else {
            "captain"
        };
        let checkpoint = self
            .store
            .command_as(actor, |c, ctx| c.captain_checkpoint(ctx, &p))?
            .checkpoint;
        let files = self
            .store
            .query(|c| {
                write_checkpoint_files(c, &self.opts.home, &self.opts.workspace, &checkpoint)
            })
            .unwrap_or_else(|e| {
                // The checkpoint is in the database either way; files are a convenience copy.
                tracing::warn!(error = %e, "checkpoint files not written");
                Vec::new()
            });
        if let Some(l) = &live {
            self.note(
                &l.id,
                &format!("Checkpoint {} written", short_id(&checkpoint.id)),
            );
        }
        let result = |rotation: &str| json!({ "checkpoint": checkpoint, "files": files, "rotation": rotation });
        let Some(live) = live.filter(|_| rotate) else {
            return Ok(result("none"));
        };
        // Captain calling this is mid-turn (it is a tool call): wait for the turn to end. The
        // person calling it while Captain is idle: rotate now.
        if caller_run.is_none() && live.state == RunState::Idle {
            self.rotate(Some(live.id.clone())).await;
            return Ok(result("done"));
        }
        self.lock().rotate_after = Some(live.id);
        Ok(result("pending"))
    }

    /// End the session that checkpointed and start a fresh one from the checkpoint.
    async fn rotate(&self, expected: Option<String>) {
        let _g = self.serial.lock().await;
        let target = {
            let mut st = self.lock();
            let t = expected.or_else(|| st.rotate_after.clone());
            st.rotate_after = None;
            t
        };
        let Some(live) = self.live() else { return };
        if target.as_deref() != Some(live.id.as_str()) || !self.daemon_driven() {
            return;
        }
        self.stop_for_switch(Some(&live)).await;
        // Through deliver, so the first input is a dock row: it is what makes the new session one
        // that can be resumed later (resumableRun).
        match self
            .deliver(Pending {
                origin: Origin::System,
                // The desktop chat knows this by its first words (`HOUSEKEEPING` in its `quiet.rs`).
                text: "Continue from the checkpoint above. Nothing new has arrived yet: unless another message came with this, answer with only \"ok\".".to_owned(),
            })
            .await
        {
            Ok((_, run_id, _)) => self.note(
                &run_id,
                &format!(
                    "Fresh session from the checkpoint (was {})",
                    short_id(&live.id)
                ),
            ),
            Err(e) => tracing::error!(error = %e, "captain rotation failed"),
        }
    }

    /// Remind Captain to checkpoint after a while or when its context fills up, and close
    /// questions nobody answered (§11).
    pub fn start_timers(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let tick = self.opts.tick;
        let shutdown = self.rt.shutdown.clone();
        let mut advanced = self.rt.clock.advanced();
        let h = tokio::spawn(async move {
            let mut t = tokio::time::interval(tick);
            t.tick().await;
            loop {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    _ = t.tick() => {}
                    r = advanced.changed() => if r.is_err() { break },
                }
                let Some(me) = me.upgrade() else { break };
                me.nudge_check().await;
                if let Err(e) = me.expire_asks() {
                    tracing::warn!(error = %e, "expiring Captain asks failed");
                }
            }
        });
        self.keep(h);
    }

    async fn nudge_check(&self) {
        let Some(live) = self.live() else { return };
        if !self.daemon_driven() || self.lock().rotate_after.is_some() {
            return;
        }
        let Ok(last) = self
            .store
            .query(captain_core::Core::captain_latest_checkpoint)
        else {
            return;
        };
        let key = format!(
            "{}|{}",
            live.id,
            last.as_ref().map_or("", |c| c.id.as_str())
        );
        if self.lock().nudged.as_deref() == Some(key.as_str()) {
            return;
        }
        let started = live.started_at.as_deref().unwrap_or(&live.created_at);
        let started_ms = ms_from_iso(started).unwrap_or(0);
        let last_ms = last
            .as_ref()
            .and_then(|c| ms_from_iso(&c.created_at))
            .unwrap_or(started_ms);
        let since = last_ms.max(started_ms);
        let age = self.rt.clock.now_ms() - since;
        let full = live
            .ctx_pct
            .is_some_and(|p| p >= self.opts.checkpoint_at_ctx_pct);
        if age < self.opts.checkpoint_every_ms && !full {
            return;
        }
        // Idle since the last checkpoint (nothing from the person or an agent): a checkpoint would
        // only restate the old one, and the fresh session would re-ask its open questions (Mac
        // mini: 11 rotations in 36 idle hours, ~$10).
        let since_cp = last
            .as_ref()
            .and_then(|c| ms_from_iso(&c.created_at))
            .unwrap_or(0);
        if !full && !self.active_since(since_cp) {
            return;
        }
        self.lock().nudged = Some(key);
        let why = if full {
            format!(
                "your context is {}% full",
                live.ctx_pct.unwrap_or(0.0).round()
            )
        } else {
            "it has been a while".to_owned()
        };
        self.notify(
            Origin::System,
            // The desktop chat knows this by its first words (`HOUSEKEEPING` in its `quiet.rs`).
            &format!(
                "Checkpoint time ({why}). Run `capi captain checkpoint --note \"<what the next session must know that the task tree and asks don't say>\"`. After this turn a fresh session continues from it. Answer whatever else came with this; otherwise answer with only \"ok\"."
            ),
        )
        .await;
    }

    /// Something the person or an agent sent Captain after `since` (ms).
    fn active_since(&self, since: i64) -> bool {
        let page = self.history(&CaptainHistoryParams {
            cursor: None,
            limit: Some(200),
        });
        page.is_ok_and(|p| {
            p.items.iter().any(|m| {
                m.kind == CaptainMessageKind::UserText
                    && matches!(m.origin, Origin::User | Origin::Agent)
                    && ms_from_iso(&m.created_at).is_some_and(|t| t > since)
            })
        })
    }

    /// Questions Captain asked the person that nobody answered within the TTL close as dismissed:
    /// left open, each fresh session asked them again.
    fn expire_asks(&self) -> Result<(), CaptainError> {
        let ttl = self.opts.ask_ttl_ms;
        let now = self.rt.clock.now_ms();
        let open = self
            .store
            .query(|c| {
                c.ask_list(&AskListParams {
                    state: Some(AskState::Open),
                    route_to: Some("user".to_owned()),
                    limit: Some(500),
                    ..AskListParams::default()
                })
            })?
            .items;
        for a in open {
            if a.author != "captain" || a.kind != AskKind::Question {
                continue;
            }
            if now - ms_from_iso(&a.created_at).unwrap_or(now) < ttl {
                continue;
            }
            let p = DismissParams {
                id: a.id.clone(),
                reason: Some(format!("expired: no answer in {}", hours(ttl))),
            };
            self.store
                .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
        }
        Ok(())
    }

    // ---- input -------------------------------------------------------------------------------

    /// The person typed in the dock.
    pub async fn send(&self, text: &str) -> Result<(String, String, SendOutcome), CaptainError> {
        let _g = self.serial.lock().await;
        if self.held_for_person() {
            return Err(
                CaptainError::new(ErrorCode::Conflict, "Captain is open in a terminal")
                    .with_hint("type there, or press Ctrl+` to bring it back to the dock"),
            );
        }
        self.deliver(Pending {
            origin: Origin::User,
            text: text.to_owned(),
        })
        .await
    }

    /// The person's words wrapped by the daemon (plan comments, a sent-back plan's note). Like a
    /// dock message it starts Captain when it is off, but the daemon wrote it, so it is a
    /// `[system]` turn (#194).
    pub async fn relay(&self, text: &str) -> Result<(), CaptainError> {
        let _g = self.serial.lock().await;
        let p = Pending {
            origin: Origin::System,
            text: text.to_owned(),
        };
        if self.held_for_person() {
            self.lock().backlog.push(p);
            return Ok(());
        }
        self.deliver(p).await.map(|_| ())
    }

    /// Input from agents or the daemon; dropped when Captain isn't running.
    pub async fn notify(&self, origin: Origin, text: &str) {
        let _g = self.serial.lock().await;
        {
            let st = self.lock();
            if st.switching || st.shutting_down {
                return;
            }
        }
        if self.live().is_none() {
            return;
        }
        let p = Pending {
            origin,
            text: text.to_owned(),
        };
        if self.held_for_person() {
            self.lock().backlog.push(p);
            return;
        }
        if let Err(e) = self.deliver(p).await {
            tracing::warn!(error = %e, "captain notify failed");
        }
    }

    /// Call with the serial lock held.
    async fn deliver(&self, p: Pending) -> Result<(String, String, SendOutcome), CaptainError> {
        let mut live = self.live();
        // Held at Claude's trust dialog (the person must trust the workspace): try again now,
        // the person may have trusted it since. A queued run never starts by itself.
        if let Some(l) = live.as_ref().filter(|l| {
            l.state == RunState::Queued
                && l.last_signal.as_deref() == Some(crate::domains::runs::service::BLOCKED_AT_TRUST)
        }) {
            let l = l.clone();
            self.stop_for_switch(Some(&l)).await;
            // Its trust ask goes with it: the new start asks again if trust is still missing.
            for a in self
                .store
                .query(|c| c.ask_open_of_run(&l.id))
                .unwrap_or_default()
            {
                let p = DismissParams {
                    id: a.id,
                    reason: Some("Captain is starting again".to_owned()),
                };
                if let Err(e) = self
                    .store
                    .command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))
                {
                    tracing::warn!(error = %e, "trust ask not closed");
                }
            }
            live = None;
        }
        let digest = if p.origin == Origin::User {
            self.digest_update(live.as_ref().and_then(|r| r.session_ref.as_deref()))
        } else {
            None
        };
        let live_session = live.as_ref().and_then(|r| r.session_ref.clone());
        // The person may have edited the task-sizing skill since this session got its
        // instructions; new work they bring should meet the current text.
        if p.origin == Origin::User
            && let Some(s) = &live_session
        {
            let now = captain_prompt(&self.policy().await);
            self.track_prompt(s, &now, true).await;
        }
        let prompt = self
            .lock()
            .prompt_pending
            .clone()
            .filter(|(s, _, _)| Some(s) == live_session.as_ref());
        let style = self.take_style_note(p.origin, live.as_ref().map(|r| r.id.as_str()));
        let extra: Vec<&str> = [
            prompt.as_ref().map(|(_, _, note)| note.as_str()),
            digest.as_ref().map(|(_, note)| note.as_str()),
            style.as_deref(),
            if p.origin == Origin::User {
                language_nudge(&p.text)
            } else {
                None
            },
        ]
        .into_iter()
        .flatten()
        .collect();
        let extra = extra.join("\n\n");
        let (turn_id, wire, row) = self.lock().chat.input(
            p.origin,
            &p.text,
            (!extra.is_empty()).then_some(extra.as_str()),
        );
        self.lock().last_note = (!extra.is_empty()).then(|| (turn_id.clone(), extra));
        if let Some(live) = live {
            self.record_logged(&live.id, &row);
            let outcome = self
                .runs
                .send_to_run(&live.id, &wire, adapter_origin(p.origin))
                .await?;
            if let Some((session, hash, _)) = &prompt {
                write_seen(&self.opts.home, session, hash).await;
                self.lock().prompt_pending = None;
            }
            self.digest_given(digest.as_ref(), live.session_ref.as_deref());
            return Ok((turn_id, live.id, outcome));
        }
        // Not running: this message starts it (or resumes its session) as the first input.
        let run = self.launch(&wire, self.opts.terminal_default).await?;
        self.digest_given(digest.as_ref(), run.session_ref.as_deref());
        self.record_logged(&run.id, &row);
        let outcome = if run.state == RunState::Queued {
            SendOutcome::Queued
        } else {
            SendOutcome::Delivered
        };
        Ok((turn_id, run.id, outcome))
    }

    /// A fresh session starts with the current instructions; a resumed one keeps those it started
    /// with, so it is handed the current text with its next input when they differ.
    async fn track_prompt(&self, session: &str, text: &str, resumed: bool) {
        let hash = prompt_hash(text);
        if !resumed {
            write_seen(&self.opts.home, session, &hash).await;
            self.lock().prompt_pending = None;
            return;
        }
        let up_to_date =
            read_seen(&self.opts.home).await == Some((session.to_owned(), hash.clone()));
        self.lock().prompt_pending =
            (!up_to_date).then(|| (session.to_owned(), hash, update_note(text)));
    }

    /// Captain's policy: the task-sizing skill's current text and its drafts directory. The skill
    /// rides in the instructions, not in each first message: 6 KB in front of the person's words
    /// made Claude Code take the whole message as a paste (Mac mini 12/21), and `prompt_rev` hands
    /// a session an edited skill once, across daemon restarts.
    async fn policy(&self) -> RunPolicy {
        let path = ensure_task_sizing_skill(&self.opts.home).await;
        let drafts = drafts_dir(&self.opts.home);
        let _ = tokio::fs::create_dir_all(&drafts).await;
        let mut p = with_drafts(captain_policy(), &drafts);
        p.reply_language = captain_reply_language(&self.rt).map(|l| match l {
            Language::Zh => ReplyLanguage::Zh,
            Language::En => ReplyLanguage::En,
        });
        p.append_prompt = Some(format!(
            "{}\n\n{}",
            task_sizing_block(&path).await,
            drafts_pointer(&drafts)
        ));
        p
    }

    /// Start Captain, resuming the newest Captain session when there is one. Call with the serial
    /// lock held.
    async fn launch(&self, brief: &str, interactive: bool) -> Result<Run, CaptainError> {
        let (latest, kept, cp) = self.store.query(|c| {
            Ok((
                c.captain_latest_run()?,
                c.captain_resumable_run()?,
                c.captain_latest_checkpoint()?,
            ))
        })?;
        // A session that wrote a rotating checkpoint is finished: the next one starts from the
        // checkpoint instead of resuming it.
        let rotated_ref = cp
            .filter(|c| c.rotate)
            .and_then(|c| c.run_id)
            .and_then(|id| self.runs.get(&id).ok())
            .and_then(|r| r.session_ref);
        let bad = self.lock().bad_session.clone();
        let resumable = kept.filter(|k| k.session_ref != bad && k.session_ref != rotated_ref);
        let prime = if resumable.is_none() {
            self.prime()?
                .get("text")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned()
        } else {
            String::new()
        };
        let full_brief = if prime.is_empty() || brief.is_empty() {
            brief.to_owned()
        } else {
            format!("{prime}\n\n{brief}")
        };
        let policy = self.policy().await;
        let instructions = captain_prompt(&policy);
        let req = StartRunRequest {
            task_id: None,
            role: RunRole::Captain,
            purpose: None,
            brief: full_brief,
            model: latest
                .as_ref()
                .map_or_else(|| self.opts.model.clone(), |r| r.model.clone()),
            effort: None,
            cwd: Some(self.opts.workspace.clone()),
            policy: Some(policy),
            adapter: None,
            resume: resumable.as_ref().map(|r| Resume {
                from: r.id.clone(),
                note: (!brief.is_empty()).then(|| brief.to_owned()),
            }),
            interactive,
            headless: false,
            trial: None,
            follow_up: false,
        };
        let run = self.runs.start_run(req, "system").await?;
        {
            let mut st = self.lock();
            st.run_id = Some(run.id.clone());
            st.mode = if interactive {
                Mode::Terminal
            } else {
                Mode::Headless
            };
            st.session_up = false;
            brief.clone_into(&mut st.launch_brief);
        }
        if let Some(session) = run.session_ref.as_deref() {
            self.track_prompt(session, &instructions, resumable.is_some())
                .await;
        }
        // A resume that fails at once can end before run_id was set.
        if let Ok(now) = self.runs.get(&run.id)
            && now.state.is_terminal()
        {
            self.ended(&now);
        }
        self.settle_trust_card(&run).await;
        self.note(
            &run.id,
            &format!(
                "{}{} ({}, {})",
                if resumable.is_none() {
                    "Captain started"
                } else {
                    "Captain resumed its session"
                },
                if interactive { " in a terminal" } else { "" },
                short_id(&run.id),
                run.model
            ),
        );
        Ok(run)
    }

    /// `/term` and ``Ctrl+` ``: the same session, in a pty the person types into, or back in the dock.
    pub async fn terminal(&self, on: bool) -> Result<Value, CaptainError> {
        let _g = self.serial.lock().await;
        let live = self.live();
        if on {
            if let Some(l) = &live
                && self.mode() == Mode::Terminal
            {
                return Ok(json!({ "run": l, "mode": Mode::Terminal }));
            }
            let untrusted = || {
                CaptainError::new(
                    ErrorCode::Conflict,
                    format!("Claude has not been trusted in {}", self.opts.workspace),
                )
                .with_hint(
                    "open `claude` there once and trust the folder; Captain stays in the dock",
                )
            };
            // Check before stopping anything: the dock keeps working when the terminal cannot open.
            // The person can trust the workspace from a Needs-you card (#393).
            if self.runs.trust_blocked(&self.opts.workspace).await
                && !self.workspace_trust_answered().await
            {
                return Err(untrusted());
            }
            let cut = self.stop_for_switch(live.as_ref()).await;
            // The terminal session picks up what the dock turn was doing instead of sitting idle.
            let run = self.launch(&resume_brief(&cut), true).await?;
            if run.state == RunState::Queued {
                // Trust changed between the check and the spawn: drop the queued run.
                self.stop_for_switch(Some(&run)).await;
                self.launch("", false).await?;
                return Err(untrusted());
            }
            // No take-over: Captain's terminal takes the person's keys directly, so agents'
            // messages are not held while the cursor sits in its pane (supervisor `direct`).
            return Ok(json!({ "run": self.runs.get(&run.id)?, "mode": self.mode() }));
        }
        // Captain always lives in its terminal here: no dock to go back to. Leaving the state as
        // it is keeps the TUI's Captain pane alive when some client still asks for the dock
        // (the web dock did, and killed the pane's session).
        if self.opts.terminal_default {
            return Ok(json!({ "run": live, "mode": self.mode() }));
        }
        if let Some(l) = &live
            && self.mode() == Mode::Headless
        {
            return Ok(json!({ "run": l, "mode": Mode::Headless }));
        }
        let cut = self.stop_for_switch(live.as_ref()).await;
        let run = self.launch("", false).await?;
        // Unanswered dock messages go first, as they were sent; then what came in meanwhile.
        let mut backlog = cut;
        backlog.append(&mut self.lock().backlog);
        for p in backlog {
            self.deliver(p).await?;
        }
        Ok(json!({ "run": self.runs.get(&run.id)?, "mode": self.mode() }))
    }

    /// Stop Captain to move it between dock and terminal. Returns the dock messages it had not
    /// answered: stopping mid-turn used to drop them (Mac mini, 12/15).
    async fn stop_for_switch(&self, live: Option<&Run>) -> Vec<Pending> {
        let Some(live) = live else { return Vec::new() };
        let cut = {
            let mut st = self.lock();
            st.switching = true;
            st.switched_out.insert(live.id.clone());
            st.chat.unanswered()
        };
        if let Err(e) = self.runs.stop_run(&live.id, StopOptions::default()).await {
            tracing::warn!(run_id = live.id, error = %e, "stopping Captain for a switch failed");
        }
        {
            let mut st = self.lock();
            st.switching = false;
            st.chat.reset();
        }
        if !cut.is_empty() {
            tracing::info!(
                run = live.id,
                count = cut.len(),
                "captain switched mid-turn; unanswered messages carried over"
            );
            self.note(
                &live.id,
                &format!(
                    "Captain was interrupted to switch views; {} unanswered message{} carried over",
                    cut.len(),
                    if cut.len() == 1 { "" } else { "s" }
                ),
            );
        }
        cut
    }

    // ---- lifecycle ---------------------------------------------------------------------------

    /// Startup (§7.2, after reconcile): resume Captain if the last daemon left it running, either
    /// by crashing (its run is `interrupted`) or by shutting down (the state file names it). With
    /// nothing left unanswered there is no first message, so the resume costs no turn; else it is
    /// told what was cut off (`unanswered`).
    pub async fn recover(&self) -> Result<(), CaptainError> {
        let named = tokio::fs::read(&self.opts.state_file)
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| v.get("resume").and_then(Value::as_str).map(str::to_owned));
        let _ = tokio::fs::remove_file(&self.opts.state_file).await;
        let Some(latest) = self.store.query(captain_core::Core::captain_latest_run)? else {
            return Ok(());
        };
        // Killed by the reconciler before it had a process: only a message makes it start again.
        let never_ran = latest.last_signal.as_deref() == Some("reconciler:never_started");
        if latest.state != RunState::Interrupted && Some(&latest.id) != named.as_ref() && !never_ran
        {
            return Ok(());
        }
        let cut = self.cut_off_by_restart(&latest)?;
        if cut.is_none() && (latest.session_ref.is_none() || never_ran) {
            return Ok(());
        }
        // Nothing Claude kept to resume: the next message starts a fresh session instead.
        if cut.is_none()
            && self
                .store
                .query(captain_core::Core::captain_resumable_run)?
                .is_none()
        {
            return Ok(());
        }
        let _g = self.serial.lock().await;
        let told = cut.map(|text| self.lock().chat.input(Origin::System, &text, None));
        let wire = told.as_ref().map_or("", |(_, wire, _)| wire.as_str());
        let run = self.launch(wire, self.opts.terminal_default).await?;
        if let Some((_, _, row)) = &told {
            self.record_logged(&run.id, row);
        }
        tracing::info!(
            from = latest.id,
            run = run.id,
            told = told.is_some(),
            "captain resumed"
        );
        if self.lock().run_id.as_deref() == Some(run.id.as_str()) {
            self.note(&run.id, "Resumed after the daemon restarted");
        }
        Ok(())
    }

    /// Daemon shutdown: remember that Captain was running, before the supervisor stops it.
    pub async fn before_shutdown(&self) {
        self.lock().shutting_down = true;
        let Some(live) = self.live() else { return };
        let body = format!("{}\n", json!({ "resume": live.id }));
        let path = self.opts.state_file.clone();
        let res = tokio::task::spawn_blocking(move || {
            use std::io::Write;
            use std::os::unix::fs::OpenOptionsExt;
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)
                .and_then(|mut f| f.write_all(body.as_bytes()))
        })
        .await;
        if !matches!(res, Ok(Ok(()))) {
            // Not fatal: the next daemon just won't resume Captain until the person writes to it.
            tracing::warn!("captain resume state not written");
        }
    }

    /// The current Captain process is gone (not by a dock ⇄ terminal switch).
    fn ended(&self, run: &Run) {
        let (fresh, brief) = {
            let mut st = self.lock();
            if st.run_id.as_deref() != Some(run.id.as_str()) {
                return;
            }
            let brief = st.launch_brief.clone();
            st.run_id = None;
            st.mode = Mode::Off;
            if run.resumed_from.is_some() && !st.session_up {
                // `--resume` could not open the session ("No conversation found"). Never try it
                // again; a message that was waiting on this start goes to a fresh session instead.
                st.bad_session.clone_from(&run.session_ref);
                st.chat.reset_but(&brief);
                (true, brief)
            } else {
                st.chat.reset();
                (false, String::new())
            }
        };
        let exit = run
            .exit_code
            .map_or_else(String::new, |c| format!(", exit {c}"));
        if !fresh {
            if self.pick_up_after_crash(run) {
                return;
            }
            self.note(&run.id, &format!("Captain stopped ({}{exit})", run.state));
            return;
        }
        self.note(
            &run.id,
            &format!(
                "Could not resume Captain's session ({}{exit}); {}",
                run.state,
                if brief.is_empty() {
                    "the next message starts a fresh one"
                } else {
                    "starting a fresh one"
                }
            ),
        );
        if brief.is_empty() {
            return;
        }
        let Some(me) = self.me.upgrade() else { return };
        tokio::spawn(async move {
            let _g = me.serial.lock().await;
            if let Err(e) = me.launch(&brief, me.opts.terminal_default).await {
                tracing::error!(error = %e, "captain: fresh start failed");
            }
        });
    }

    // ---- events ------------------------------------------------------------------------------

    fn on_agent_event(&self, m: &AgentEventMsg) {
        let rows = {
            let mut st = self.lock();
            if st.run_id.as_deref() != Some(m.run_id.as_str()) {
                return;
            }
            if matches!(m.event, captain_adapters::AgentEvent::SessionStarted { .. }) {
                st.session_up = true;
            }
            if matches!(m.event, captain_adapters::AgentEvent::TurnEnded { .. }) {
                st.crashes = 0;
            }
            st.chat.on_event(&m.event)
        };
        for row in &rows {
            self.record_logged(&m.run_id, row);
        }
        if matches!(m.event, captain_adapters::AgentEvent::TurnEnded { .. })
            && self.lock().rotate_after.as_deref() == Some(m.run_id.as_str())
            && let Some(me) = self.me.upgrade()
        {
            tokio::spawn(async move { me.rotate(None).await });
        }
    }

    /// Captain exits, agents' runs end, tasks change state, asks routed to Captain (§11).
    async fn on_core_event(&self, e: &PublishedEvent) {
        let j = &e.json;
        let kind = j.get("type").and_then(Value::as_str).unwrap_or_default();
        let actor = j.get("actor").and_then(Value::as_str).unwrap_or_default();
        if kind == "ask.answered"
            && let Some(me) = self.me.upgrade()
        {
            let (id, by) = (e.entity_id.clone(), actor.to_owned());
            // Takes the serial lock: never inside this listener, which delivers Captain's input.
            tokio::spawn(async move { me.on_ask_answered(&id, &by).await });
        }
        let current = self.lock().run_id.clone();
        if kind == "run.ended" && current.as_deref() == Some(e.entity_id.as_str()) {
            {
                let st = self.lock();
                if st.switched_out.contains(&e.entity_id) || st.shutting_down {
                    return;
                }
            }
            if let Ok(run) = self.runs.get(&e.entity_id) {
                self.ended(&run);
            }
            return;
        }
        if self.live().is_none() {
            return;
        }
        let own = current.as_ref().map(|id| format!("run:{id}"));
        if actor == "captain" || Some(actor) == own.as_deref() {
            if kind == "task.created" {
                self.made(&e.entity_id, j);
            }
            return;
        }
        let text = match kind {
            "run.ended" => self.run_ended_news(&e.entity_id),
            "task.updated" => {
                let intent = j
                    .get("payload")
                    .and_then(|p| p.get("after"))
                    .and_then(|a| a.get("intent"))
                    .and_then(Value::as_str);
                match intent {
                    Some(i @ ("verify" | "blocked" | "done")) => {
                        self.task_news(&e.entity_id, i, actor)
                    }
                    _ => self.structure_news(kind, &e.entity_id, j, actor),
                }
            }
            "task.created" | "task.deleted" | "task.archived" | "task.unarchived"
            | "task.moved" => self.structure_news(kind, &e.entity_id, j, actor),
            "ask.created" => self.ask_news(&e.entity_id),
            "trial.done" => self.trial_news(&e.entity_id, j),
            _ => None,
        };
        if let Some(t) = text {
            self.notify(Origin::Agent, &t).await;
        }
    }

    fn run_ended_news(&self, run_id: &str) -> Option<String> {
        let run = self.runs.get(run_id).ok()?;
        // Stopped at the trust dialog and started again by the daemon: nothing for Captain to do.
        // A trial's variants and verifiers end in bulk; only the trial's end is news (§21.2).
        if run.role == RunRole::Captain || ended_for_restart(&run) || run.trial_id.is_some() {
            return None;
        }
        // The person stopped it themselves: telling Captain only fills its terminal with
        // Claude's long relay notice (desktop acceptance 12/20).
        if self.runs.take_stopped_by_person(&run.id) {
            return None;
        }
        let task = run
            .task_id
            .as_deref()
            .and_then(|t| self.store.query(|c| c.task_get(t)).ok())
            .map(|g| g.task);
        if let Some(t) = &task
            && routine_end(&run, Some(t.task.intent))
            && self.quiet_tree(&t.task.id)
        {
            return None;
        }
        let exit = run
            .exit_code
            .map_or_else(String::new, |c| format!(" (exit {c})"));
        // A plan check runs as a verifier; named by its role, Captain told the person "the
        // verifier finished" about a draft nobody had verified (#194).
        let job = if run.purpose == Some(RunPurpose::PlanCheck) {
            "plan check".to_owned()
        } else {
            run.role.to_string()
        };
        let on = task.as_ref().map_or_else(String::new, |t| {
            format!(" on task {}", self.task_ref(&t.task.id, &t.task.title))
        });
        Some(format!(
            "Run {} ({job}{on}) ended: {}{exit}.",
            short_id(&run.id),
            run.state
        ))
    }

    fn trial_news(&self, task_id: &str, j: &Value) -> Option<String> {
        let trial = j.get("payload")?.get("trialId")?.as_str()?;
        let task = self.store.query(|c| c.task_get(task_id)).ok()?.task;
        if self.quiet_tree(&task.task.id) {
            return None;
        }
        Some(format!(
            "Eval {trial} on task {} is done: compare with `capi eval show {trial}`.",
            self.task_ref(&task.task.id, &task.task.title)
        ))
    }

    fn task_news(&self, task_id: &str, intent: &str, actor: &str) -> Option<String> {
        let task = self.store.query(|c| c.task_get(task_id)).ok()?.task;
        // In a driven tree only the outcome of the whole is news: done or blocked at the top.
        if (task.task.parent_id.is_some() || intent == "verify") && self.quiet_tree(&task.task.id) {
            return None;
        }
        let what = self.task_ref(&task.task.id, &task.task.title);
        Some(task_news(&what, intent, actor, &actor_label(actor)))
    }

    fn ask_news(&self, ask_id: &str) -> Option<String> {
        let ask = self.store.query(|c| c.ask_get(ask_id)).ok()?.ask;
        if ask.route_to != "captain" {
            return None;
        }
        let on = ask
            .task_id
            .as_deref()
            .map_or_else(String::new, |t| format!(" on task {}", short_id(t)));
        Some(format!(
            "Question {} from {}{on}: {}\nAnswer it with `capi ask answer {} --text \"…\"`, or ask the person.",
            short_id(&ask.id),
            ask.author,
            ask.body,
            short_id(&ask.id)
        ))
    }

    /// A task as Captain reads it in an event: with who created it (#194).
    fn task_ref(&self, id: &str, title: &str) -> String {
        let by = self
            .store
            .query(|c| c.creator_of("task", id))
            .ok()
            .flatten();
        let by = by.map_or_else(String::new, |a| {
            format!(" (created by {})", creator_label(&a))
        });
        format!("{} \"{title}\"{by}", short_id(id))
    }

    fn quiet_tree(&self, task_id: &str) -> bool {
        self.store
            .query(|c| {
                let nodes = c.task_nodes()?;
                Ok(quiet_tree(&nodes, task_id, self.opts.scheduler_on, |id| {
                    c.approved_from_draft(id).unwrap_or(false)
                }))
            })
            .unwrap_or(false)
    }
}

impl crate::run_control::CaptainInbox for Captain {
    fn relay<'a>(
        &'a self,
        text: &'a str,
    ) -> crate::domain::BoxFuture<'a, Result<(), CaptainError>> {
        Box::pin(Self::relay(self, text))
    }

    fn notify<'a>(
        &'a self,
        origin: captain_adapters::Origin,
        text: &'a str,
    ) -> crate::domain::BoxFuture<'a, ()> {
        Box::pin(Self::notify(self, core_origin(origin), text))
    }

    fn style_note(&self, run_id: &str, text: &str) {
        self.keep_style_note(run_id, text);
    }
}

/// Who created a task, as Captain reads it: the person, Captain itself, or a run.
fn creator_label(actor: &str) -> String {
    match actor {
        "user" => "the person, by hand".to_owned(),
        "captain" => "you".to_owned(),
        _ => actor_label(actor),
    }
}

/// `run:r_<32 hex>` → `run r_1a2b3c4d`: the short form people and Captain use.
fn actor_label(actor: &str) -> String {
    actor
        .strip_prefix("run:")
        .map_or_else(|| actor.to_owned(), |id| format!("run {}", short_id(id)))
}

/// First message of a terminal session that took over an unfinished dock turn; empty for none.
fn resume_brief(cut: &[Pending]) -> String {
    if cut.is_empty() {
        return String::new();
    }
    let msgs: Vec<String> = cut.iter().map(|p| wire_text(p.origin, &p.text)).collect();
    format!(
        "[system] Your last turn was cut off when the person moved you into a terminal. Continue with what you were asked:\n\n{}",
        msgs.join("\n\n")
    )
}

fn hours(ms: i64) -> String {
    if ms >= 3_600_000 {
        format!("{} h", (ms + 1_800_000) / 3_600_000)
    } else {
        format!("{} s", (ms + 500) / 1000)
    }
}

/// The last `max` bytes of a file and whether it was cut, or `None` when it can't be read.
async fn read_tail(path: &Path, max: u64) -> Option<(String, bool)> {
    use tokio::io::{AsyncReadExt, AsyncSeekExt};
    let mut f = tokio::fs::File::open(path).await.ok()?;
    let size = f.metadata().await.ok()?.len();
    let from = size.saturating_sub(max);
    f.seek(std::io::SeekFrom::Start(from)).await.ok()?;
    let mut buf = Vec::new();
    f.read_to_end(&mut buf).await.ok()?;
    Some((String::from_utf8_lossy(&buf).into_owned(), from > 0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_nudge_needs_two_han_characters() {
        assert!(language_nudge("hello").is_none());
        assert!(language_nudge("a 中 b").is_none());
        assert!(language_nudge("你好").is_some());
    }

    #[test]
    fn captain_policy_refuses_writes() {
        let p = captain_policy();
        let deny = p.deny_rules.unwrap_or_default();
        assert!(deny.iter().any(|r| r == "Bash(gh pr create*)"));
        assert!(deny.iter().any(|r| r.starts_with("Bash(git commit")));
        let p = with_drafts(captain_policy(), Path::new("/h/captain/drafts"));
        assert!(
            p.allow_rules
                .unwrap_or_default()
                .contains(&"Write(//h/captain/drafts/**)".to_owned())
        );
        assert_eq!(p.writes_only_in.as_deref(), Some("/h/captain/drafts"));
    }

    #[test]
    fn labels_and_hours() {
        assert_eq!(
            actor_label("run:r_0123456789abcdef0123456789abcdef"),
            "run r_89abcdef"
        );
        assert_eq!(creator_label("user"), "the person, by hand");
        assert_eq!(hours(72 * 3_600_000), "72 h");
        assert_eq!(hours(1500), "2 s");
        assert_eq!(resume_brief(&[]), "");
    }
}
