//! Captain as a long-lived run (§11, TS `domains/captain/service.ts`): starts on the first
//! message, resumes its session after a restart, tags every input with its origin and files
//! Captain's output under the turn that caused it. Talks to processes only through [`Runs`].
//!
//! Bus messages arrive on the store's lock or on the supervisor's threads, so listeners only queue
//! them; one task works through the queue in order.

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError, Weak};
use std::time::Duration;

use captain_core::domains::asks::DismissParams;
use captain_core::{
    CaptainHistoryParams, CaptainMessage, CaptainMessageKind, Origin, Page, Run, RunRole, RunState,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Serialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;

mod answers;
mod beside;
mod changes;
mod connectors;
mod cooling;
mod crashed;
mod digest_note;
mod done_news;
mod last_question;
mod launch;
mod made;
mod outage;
mod part_pr;
mod policy;
mod pr;
mod pr_after;
mod pr_agreed;
mod pr_awaited;
mod pr_begun;
mod pr_grew;
pub(super) mod pr_list;
mod pr_promised;
mod pr_read;
mod pr_stacked;
mod pr_theirs;
mod pr_when_done;
mod pr_when_ready;
mod raw;
mod recall;
mod recheck_news;
mod reviewed;
mod rotation;
mod structure;
mod style_note;
mod trust_ask;
mod unanswered;
mod unrecorded;
mod upkeep;

pub use policy::{captain_policy, drafts_dir};
pub use pr::PrOrder;
pub use pr_promised::MergeWhenDone;
pub use pr_read::ReadPr;

use policy::{drafts_pointer, with_drafts};

use changes::{actor_label, creator_label};

use super::chat::{Chat, ChatRow, Pending, wire_text};
use super::checkpoint::prime_text;
use super::prompt_rev::{changed_note, prompt_mark, read_seen, write_seen};
use crate::bus::Subscription;
use crate::config::DaemonConfig;
use crate::domains::app_language::language_nudge;
use crate::domains::runs::Runs;
use crate::domains::verify::in_flight::InFlightFile;
use crate::events::{Committed, PublishedEvent};
use crate::own_lock::{self, OwnGuard};
use crate::run_control::{AgentEventMsg, SendOutcome};
use crate::runtime::Runtime;
use crate::store::Store;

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
    /// Quiet for this long, a long conversation is replaced (`cooling`).
    pub checkpoint_idle_ms: i64,
    pub checkpoint_idle_ctx_pct: f64,
    pub ask_ttl_ms: i64,
    /// The news that a task is done waits this long for the checks of its PR.
    pub done_wait_ms: i64,
    /// The scheduler starts approved trees' leaders and workers.
    pub scheduler_on: bool,
    pub auto_verify: bool,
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
            // Every step reads the whole conversation again: at 70 that was 73% of what the chat
            // cost in a busy half hour (12/24).
            checkpoint_at_ctx_pct: cfg
                .seconds("CAPTAIN_CHECKPOINT_AT_CTX_PCT", 40.0)
                .min(100.0),
            checkpoint_idle_ms: (cfg.seconds("CAPTAIN_CHECKPOINT_IDLE_MIN", 50.0) * 60_000.0)
                as i64,
            // The replacement costs about $0.36, for nothing when the person is back within the hour.
            // At 22% it saved $0.32, or less than half of that when they come the next day (12/24).
            checkpoint_idle_ctx_pct: cfg.seconds("CAPTAIN_CHECKPOINT_IDLE_CTX_PCT", 25.0),
            ask_ttl_ms: (cfg.seconds("CAPTAIN_ASK_TTL_H", 72.0) * 3_600_000.0) as i64,
            done_wait_ms: (cfg.seconds("CAPTAIN_DONE_WAIT_S", 600.0) * 1000.0) as i64,
            scheduler_on: cfg.flag("CAPTAIN_SCHEDULER"),
            auto_verify: cfg.flag("CAPTAIN_AUTO_VERIFY"),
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
    /// The connectors the current run was launched with (`connectors`).
    tools: connectors::Tools,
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
    last_note: Option<beside::LastNote>,
    beside: Option<beside::Beside>,
    /// Words of the person's that `deliver` sent, until their prompt comes back by the hook.
    delivered: Vec<String>,
    /// The session that last began from a checkpoint (`None` while it is being started), and how
    /// full it was then (`grown`).
    afresh: Option<(Option<String>, Option<f64>)>,
    /// News that waits for the next message (`mention`).
    mentions: Vec<String>,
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
    done_news: done_news::Waiting,
    ended_prs: pr_list::Ended,
    merge_refused: pr_when_ready::Refused,
    merge_promises: pr_promised::Promises,
    /// Answers Captain may not have heard yet, with who gave them (`answers.rs`).
    untold: InFlightFile<String>,
    unrecorded: unrecorded::Rows,
    /// One order on a PR at a time, so none is carried out twice.
    pr_orders: tokio::sync::Mutex<pr_begun::Begun>,
}

impl std::fmt::Debug for Captain {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Quoll").finish_non_exhaustive()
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
        let pr_orders = tokio::sync::Mutex::new(pr_begun::Begun::new(&opts.home));
        let untold = InFlightFile::named(&opts.home, "captain-answers-untold.json");
        untold.load();
        let unrecorded = unrecorded::Rows::new(&opts.home);
        let ended_prs = pr_list::Ended::new(&opts.home);
        let merge_refused = pr_when_ready::Refused::new(&opts.home);
        let merge_promises = pr_promised::Promises::new(&opts.home);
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
                tools: connectors::Tools::new(),
                prompt_pending: None,
                bad_session: None,
                rotate_after: None,
                nudged: None,
                last_note: None,
                beside: None,
                delivered: Vec::new(),
                afresh: None,
                mentions: Vec::new(),
                style_note: None,
            }),
            serial: tokio::sync::Mutex::new(()),
            me: me.clone(),
            subs: Mutex::new(Vec::new()),
            tasks: Mutex::new(Vec::new()),
            done_news: done_news::Waiting::default(),
            ended_prs,
            merge_refused,
            merge_promises,
            untold,
            unrecorded,
            pr_orders,
        })
    }

    fn lock(&self) -> OwnGuard<'_, State> {
        own_lock::lock(&self.st)
    }

    /// Start listening to agent events and committed events. Call once, before the socket serves.
    pub fn listen(self: &Arc<Self>) {
        let (tx, mut rx) = mpsc::unbounded_channel::<Inbound>();
        let agent_tx = tx.clone();
        let a = self.rt.bus.on(move |m: &AgentEventMsg| {
            let _ = agent_tx.send(Inbound::Agent(m.clone()));
        });
        let me = Arc::downgrade(self);
        let c = self.rt.bus.on(move |m: &Committed| {
            if let Some(me) = me.upgrade() {
                me.keep_untold(m);
            }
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
                    Inbound::Agent(m) => {
                        me.note_read(&m).await;
                        me.on_agent_event(&m);
                    }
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
                "only Quoll may say",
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
                CaptainError::new(ErrorCode::Conflict, "Quoll is open in a terminal")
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

    /// Input from agents or the daemon; dropped when Captain isn't running. False when it was.
    pub async fn notify(&self, origin: Origin, text: &str) -> bool {
        let _g = self.serial.lock().await;
        {
            let st = self.lock();
            if st.switching || st.shutting_down {
                return false;
            }
        }
        if self.live().is_none() {
            return false;
        }
        let p = Pending {
            origin,
            text: text.to_owned(),
        };
        if self.held_for_person() {
            self.lock().backlog.push(p);
            return true;
        }
        let told = self.deliver(p).await;
        if let Err(e) = &told {
            tracing::warn!(error = %e, "captain notify failed");
        }
        told.is_ok()
    }

    /// Call with the serial lock held.
    async fn deliver(&self, p: Pending) -> Result<(String, String, SendOutcome), CaptainError> {
        let before = self.last_noted();
        let sent = self.deliver_now(p).await;
        if sent.is_err() && self.last_noted() != before {
            let note = self.lock().last_note.take();
            self.mention_again(note.map(|n| n.mentions).unwrap_or_default());
        }
        sent
    }

    async fn deliver_now(&self, p: Pending) -> Result<(String, String, SendOutcome), CaptainError> {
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
                    reason: Some("Quoll is starting again".to_owned()),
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
        // The same conversation goes on in the new process: what it was told already counts.
        let talk = live.clone();
        if p.origin == Origin::User
            && let Some(l) = live.take_if(|l| self.wants_new_tools(l))
        {
            self.stop_for_switch(Some(&l)).await;
        }
        let digest = if p.origin == Origin::User {
            self.digest_update(talk.as_ref().and_then(|r| r.session_ref.as_deref()))
        } else {
            None
        };
        let live_session = live.as_ref().and_then(|r| r.session_ref.clone());
        // The person may have edited the task-sizing skill since this session got its
        // instructions; new work they bring should meet the current text.
        if p.origin == Origin::User
            && let Some(s) = &live_session
        {
            let now = self.policy().await;
            self.track_prompt(s, &now, true).await;
        }
        let prompt = self
            .lock()
            .prompt_pending
            .clone()
            .filter(|(s, _, _)| Some(s) == live_session.as_ref());
        let style = self.take_style_note(p.origin, talk.as_ref().map(|r| r.id.as_str()));
        let mentions = self.take_mentions();
        let mentioned = mentions.join("\n\n");
        let extra: Vec<&str> = [
            prompt.as_ref().map(|(_, _, note)| note.as_str()),
            digest.as_ref().map(|(_, note)| note.as_str()),
            (!mentions.is_empty()).then_some(mentioned.as_str()),
            style.as_deref(),
            if p.origin == Origin::User {
                language_nudge(&p.text, self.reply_language())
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
        if p.origin == Origin::User {
            self.sent_whole(&wire);
        }
        self.noted(&turn_id, extra, mentions);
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
    async fn track_prompt(
        &self,
        session: &str,
        policy: &captain_adapters::RunPolicy,
        resumed: bool,
    ) {
        let mark = prompt_mark(policy);
        if !resumed {
            write_seen(&self.opts.home, session, &mark).await;
            self.lock().prompt_pending = None;
            return;
        }
        let seen = read_seen(&self.opts.home)
            .await
            .and_then(|(of, had)| (of == session).then_some(had));
        let pending = (seen.as_ref() != Some(&mark)).then(|| {
            let note = changed_note(policy, seen.as_deref());
            (session.to_owned(), mark, note)
        });
        self.lock().prompt_pending = pending;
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
            let run = m.run_id.clone();
            tokio::spawn(async move { me.turn_after_checkpoint(&run).await });
        }
    }
}

impl crate::run_control::CaptainInbox for Captain {
    fn send<'a>(
        &'a self,
        text: &'a str,
    ) -> crate::domain::BoxFuture<'a, Result<SendOutcome, CaptainError>> {
        Box::pin(async move { Self::send(self, text).await.map(|(_, _, outcome)| outcome) })
    }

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
        Box::pin(async move {
            Self::notify(self, core_origin(origin), text).await;
        })
    }

    fn beside<'a>(
        &'a self,
        run_id: &'a str,
        text: &'a str,
    ) -> crate::domain::BoxFuture<'a, Option<String>> {
        Box::pin(self.beside_words(run_id, text))
    }

    fn mention(&self, text: &str) {
        Self::mention(self, Origin::System, text);
    }

    fn style_note(&self, run_id: &str, text: &str) {
        self.keep_style_note(run_id, text);
    }

    fn passed_on(&self, task_id: &str) {
        self.changed_for(task_id);
    }

    fn go_on<'a>(
        &'a self,
        run_id: &'a str,
        by: crate::run_control::StoppedBy,
    ) -> crate::domain::BoxFuture<'a, bool> {
        Box::pin(self.give_back(run_id, by))
    }
}

#[cfg(test)]
mod tests;
