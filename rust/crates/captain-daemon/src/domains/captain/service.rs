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

use captain_adapters::{PermissionMode, RunPolicy};
use captain_core::domains::asks::DismissParams;
use captain_core::{
    AddMessageParams, CaptainHistoryParams, CaptainMessage, CaptainMessageKind, Origin, Page, Run,
    RunRole, RunState,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

mod answers;
mod changes;
mod crashed;
mod digest_note;
mod launch;
mod made;
mod raw;
mod recall;
mod structure;
mod style_note;
mod trust_ask;
mod unanswered;
mod upkeep;

use changes::{actor_label, creator_label};

use super::chat::{Chat, ChatRow, Pending, wire_text};
use super::checkpoint::prime_text;
use super::prompt_rev::{captain_prompt, prompt_hash, read_seen, update_note, write_seen};
use crate::bus::Subscription;
use crate::config::DaemonConfig;
use crate::domains::runs::Runs;
use crate::domains::runs::policy::DANGEROUS_BASH;
use crate::events::{Committed, PublishedEvent};
use crate::run_control::{AgentEventMsg, SendOutcome, git_writes};
use crate::runtime::Runtime;
use crate::store::Store;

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

    // ---- checkpoints ---------------------------------------------------------------------------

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

    // ---- lifecycle ---------------------------------------------------------------------------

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

#[cfg(test)]
mod tests {
    use super::launch::resume_brief;
    use super::upkeep::hours;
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
