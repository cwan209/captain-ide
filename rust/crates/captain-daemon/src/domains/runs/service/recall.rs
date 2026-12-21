//! Taking back a message the person sent to an agent in its terminal. The adapter knows the keys
//! and reads the agent's own log; here they are pressed one at a time, each only on a screen that
//! shows an empty input box, and each result is checked before the next.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use captain_adapters::claude_code::recall::same_message;
use captain_adapters::{
    Adapter, AgentEvent, InputState, Origin, RecallKeys, ScreenProbe, SendAction,
};
use captain_core::Run;
use captain_protocol::CaptainError;
use tokio::io::{AsyncReadExt as _, AsyncSeekExt as _};
use tokio::time::{Instant, sleep};

use super::{Runs, conflict, lock};
use crate::run_control::AgentEventMsg;
use crate::supervisor::DeliverResult;

/// A session log grows to many MB; the newest message is near its end.
const LOG_TAIL: u64 = 4 * 1024 * 1024;
/// Claude writes its log in batches ~100–200 ms behind its screen.
const LOG_LAG: Duration = Duration::from_millis(1500);
const STOP_WAIT: Duration = Duration::from_secs(4);
/// From the turn's stop to its message being back in the box (70 ms measured).
const BOX_WAIT: Duration = Duration::from_millis(500);
const POLL: Duration = Duration::from_millis(40);

impl Runs {
    /// The person's newest message still held by the daemon (the agent is starting): out of the
    /// queue, never sent.
    pub fn unqueue_newest(
        &self,
        run_id: &str,
        meant: Option<&str>,
    ) -> Result<Option<String>, CaptainError> {
        let mut st = lock(&self.st);
        let Some(q) = st.queued.get_mut(run_id) else {
            return Ok(None);
        };
        let Some(i) = q.iter().rposition(|m| m.origin == Origin::User) else {
            return Ok(None);
        };
        if meant.is_some_and(|m| !same_message(&q[i].text, m)) {
            return Err(conflict(
                "there is a newer message: take that one back first",
            ));
        }
        Ok(Some(q.remove(i).text))
    }

    /// The agent will not use this message: it is not lost words to pass on when the run ends.
    pub fn forget_unread(&self, run_id: &str, text: &str) {
        let mut st = lock(&self.st);
        if let Some(v) = st.unread.get_mut(run_id) {
            v.retain(|(t, _)| !same_message(t, text) && !same_message(text, t));
            if v.is_empty() {
                st.unread.remove(run_id);
            }
        }
    }

    /// Where the agent's own log has the message, given a moment to be written.
    pub async fn input_state(&self, run: &Run, text: &str) -> Result<InputState, CaptainError> {
        let adapter = self.adapter(&run.adapter)?;
        let deadline = Instant::now() + LOG_LAG;
        loop {
            let (log, _) = self.log_tail(run, None).await;
            let state = adapter.input_state(&log, text);
            if state != InputState::Unknown || Instant::now() >= deadline {
                return Ok(state);
            }
            sleep(POLL).await;
        }
    }

    /// Pulls the queued messages back out of the agent. `Some`: `text` came back unread, with the
    /// person's other queued messages, which must be sent again. `None`: the agent took it first.
    pub async fn pull_queued(
        &self,
        run: &Run,
        text: &str,
    ) -> Result<Option<Vec<String>>, CaptainError> {
        let (adapter, keys) = self.recall_keys(run)?;
        let (_, from) = self.log_tail(run, None).await;
        self.press_keys(run, &adapter, keys.pull_queue).await?;
        let deadline = Instant::now() + LOG_LAG;
        let back = loop {
            let (log, _) = self.log_tail(run, Some(from)).await;
            let back = adapter.pulled_back(&log);
            if back.iter().any(|m| same_message(m, text)) {
                break Some(back);
            }
            if Instant::now() >= deadline {
                break None;
            }
            sleep(POLL).await;
        };
        self.clear_box(run, &adapter, keys).await?;
        Ok(back.map(|mut all| {
            if let Some(i) = all.iter().rposition(|m| same_message(m, text)) {
                all.remove(i);
            }
            all
        }))
    }

    /// Stops the agent's turn. True: it had put out nothing yet, so it gave the message back and
    /// dropped it from the conversation.
    pub async fn stop_turn(&self, run: &Run) -> Result<bool, CaptainError> {
        let (adapter, keys) = self.recall_keys(run)?;
        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<bool>();
        let id = run.id.clone();
        let _sub = self.rt.bus.on(move |m: &AgentEventMsg| {
            let stopped = match m.event {
                AgentEvent::Interrupted => true,
                AgentEvent::TurnEnded { .. } => false,
                _ => return,
            };
            if m.run_id == id {
                let _ = tx.send(stopped);
            }
        });
        // Once only: a second Esc on an empty box opens Claude's rewind menu.
        self.press_keys(run, &adapter, keys.stop_turn).await?;
        let stopped = tokio::time::timeout(STOP_WAIT, rx.recv()).await;
        if stopped != Ok(Some(true)) {
            return Err(conflict("Captain's turn ended before it could be stopped"));
        }
        let deadline = Instant::now() + BOX_WAIT;
        while Instant::now() < deadline {
            if self
                .sup
                .probe(&run.id)
                .is_some_and(|s| adapter.box_has_text(&s))
            {
                self.clear_box(run, &adapter, keys).await?;
                return Ok(true);
            }
            sleep(POLL).await;
        }
        Ok(false)
    }

    fn recall_keys(&self, run: &Run) -> Result<(Arc<dyn Adapter>, RecallKeys), CaptainError> {
        let adapter = self.adapter(&run.adapter)?;
        let keys = adapter
            .recall_keys()
            .ok_or_else(|| conflict("this agent's messages cannot be taken back"))?;
        Ok((adapter, keys))
    }

    /// Only on an empty input box: Esc or Up in a question's dialog would answer or move in it.
    async fn press_keys(
        &self,
        run: &Run,
        adapter: &Arc<dyn Adapter>,
        keys: &str,
    ) -> Result<(), CaptainError> {
        let action = SendAction::Pty {
            bytes: keys.to_owned(),
            require_input_prompt: true,
        };
        let at_prompt = |s: &ScreenProbe| adapter.is_at_input_prompt(s);
        match self.sup.deliver(&run.id, &action, &at_prompt).await {
            DeliverResult::Delivered => Ok(()),
            DeliverResult::NotAtPrompt | DeliverResult::Failed => Err(conflict(
                "Captain's terminal has a question open or text typed in it",
            )
            .with_hint("finish that in its terminal first")),
        }
    }

    /// Text left in the box would make the next message miss the empty prompt it needs.
    async fn clear_box(
        &self,
        run: &Run,
        adapter: &Arc<dyn Adapter>,
        keys: RecallKeys,
    ) -> Result<(), CaptainError> {
        let action = SendAction::Pty {
            bytes: keys.clear_box.to_owned(),
            require_input_prompt: false,
        };
        self.sup.deliver(&run.id, &action, &|_| true).await;
        let at_prompt = |s: &ScreenProbe| adapter.is_at_input_prompt(s);
        if !self.sup.wait_for_prompt(&run.id, &at_prompt, LOG_LAG).await {
            tracing::warn!(run_id = run.id, "the input box was not cleared");
        }
        Ok(())
    }

    /// The run's session log from byte `from` (default: its tail), and the log's size.
    async fn log_tail(&self, run: &Run, from: Option<u64>) -> (String, u64) {
        let empty = (String::new(), from.unwrap_or(0));
        let (Ok(adapter), Some(session)) = (self.adapter(&run.adapter), run.session_ref.as_deref())
        else {
            return empty;
        };
        let vars = self.rt.config.vars();
        let mut paths: Vec<PathBuf> = Vec::new();
        // The agent sees the resolved directory (macOS: /var → /private/var).
        if let Ok(real) = tokio::fs::canonicalize(&run.cwd).await {
            paths.extend(adapter.session_log_paths(vars, &real.display().to_string(), session));
        }
        paths.extend(adapter.session_log_paths(vars, &run.cwd, session));
        for p in paths {
            let Ok(mut f) = tokio::fs::File::open(&p).await else {
                continue;
            };
            let size = f.metadata().await.map_or(0, |m| m.len());
            let start = from.unwrap_or_else(|| size.saturating_sub(LOG_TAIL));
            let mut buf = Vec::new();
            if f.seek(std::io::SeekFrom::Start(start)).await.is_ok()
                && f.read_to_end(&mut buf).await.is_ok()
            {
                return (String::from_utf8_lossy(&buf).into_owned(), size);
            }
        }
        empty
    }
}
