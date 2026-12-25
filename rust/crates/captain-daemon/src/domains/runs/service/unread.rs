//! The messages a run has not read yet, kept in its directory so that the next daemon can give them
//! to the run that carries on. They were in memory only, and Claude does not bring its own input
//! queue back on `--resume` (2.1.356): a restart lost them, and nobody was told (12/22).
//!
//! A message Claude takes from its queue starts a turn that no hook announces, so its log says
//! whether that turn is over. In doubt a message is given again: the agent has the conversation and sees that it did it.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use captain_adapters::claude_code::recall::{self, same_message};
use captain_adapters::{InputState, Origin};
use captain_core::{AgentStatus, Run, RunState};
use serde::{Deserialize, Serialize};
use tokio::sync::OwnedMutexGuard;

use super::{Queued, Runs, State, lock, uuid_v4};
use crate::files::{keep, keep_json, kept};
use crate::runtime::private_dir;

const FILE: &str = "unread.json";
const SUBMIT_POLL: std::time::Duration = std::time::Duration::from_millis(20);
/// The hook comes within 100 ms; an agent without hooks must not hold the rest up for long.
const SUBMIT_WAIT: std::time::Duration = std::time::Duration::from_secs(2);
/// Claude logs that it took a queued message a moment after the turn it waited for.
const TAKEN_LOG_LAG: std::time::Duration = std::time::Duration::from_millis(1500);

/// A message handed to the agent, until it is known to have read it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Sent {
    message: Queued,
    at: String,
    /// Sent while a turn ran. Else it starts one, and its prompt hook follows at once.
    busy: bool,
    stage: Stage,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Stage {
    /// Part of the prompt its process starts with.
    Opening,
    Sending,
    Delivered,
    /// Claude 2.1.353 fires the hook of what is typed mid-turn as it queues it, not as it reads it.
    InQueue,
    /// The turn it waited for ended, which is when Claude starts on its queue.
    Used,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct Kept {
    sent: Vec<Sent>,
    queued: Vec<Queued>,
}

impl Kept {
    /// Adds what is not in it yet.
    fn add(&mut self, more: Kept) {
        for s in more.sent {
            if !self.has(&s.message.msg_id) {
                self.sent.push(s);
            }
        }
        for m in more.queued {
            if !self.has(&m.msg_id) {
                self.queued.push(m);
            }
        }
    }

    fn has(&self, msg_id: &str) -> bool {
        let sent = self.sent.iter().map(|s| &s.message);
        sent.chain(&self.queued).any(|m| m.msg_id == msg_id)
    }
}

impl Sent {
    /// Its prompt hook came, also when Claude only put it in its queue.
    fn taken(&self) -> bool {
        matches!(self.stage, Stage::InQueue | Stage::Used)
    }
}

fn persons(messages: impl IntoIterator<Item = Queued>) -> impl Iterator<Item = String> {
    let theirs = messages.into_iter().filter(|m| m.origin == Origin::User);
    theirs.map(|m| m.text)
}

impl State {
    /// Forgets the messages `gone` picks.
    fn drop_sent(&mut self, run_id: &str, gone: impl Fn(&Sent) -> bool) {
        if let Some(v) = self.unread.get_mut(run_id) {
            v.retain(|s| !gone(s));
            if v.is_empty() {
                self.unread.remove(run_id);
            }
        }
    }
}

/// Whether the agent needs a message no more, by where its session log has it, else by what its
/// hooks said. `idle`: the run read as idle, so a turn on this message is one nobody knows of. In
/// any other state the run is resumed as cut off, and has the message in its conversation.
fn dealt_with(s: &Sent, state: InputState, idle: bool) -> bool {
    // Unannounced, its turn never began, or was cut off as it did.
    if s.stage == Stage::Sending || !s.busy {
        return false;
    }
    match state {
        InputState::Unknown => s.stage == Stage::Used,
        InputState::Queued => false,
        InputState::Working { .. } => !idle,
        InputState::Done => true,
    }
}

impl Runs {
    fn unread_file(&self, run_id: &str) -> PathBuf {
        self.sup.run_dir(run_id).join(FILE)
    }

    /// Written under the lock, so that an older state never replaces a newer one.
    pub(super) fn save_unread(&self, st: &State, run_id: &str) {
        // Its process went with this daemon: what it had not read is the next one's to give.
        if st.left_for_next.contains(run_id) {
            return;
        }
        let mut kept = Kept {
            sent: st.unread.get(run_id).cloned().unwrap_or_default(),
            queued: st.queued.get(run_id).cloned().unwrap_or_default(),
        };
        if st.left_for_captain.contains(run_id) {
            let mut left = self.kept(run_id).unwrap_or_default();
            left.add(kept);
            kept = left;
        }
        self.write_unread(run_id, &kept);
    }

    fn write_unread(&self, run_id: &str, kept: &Kept) {
        let file = self.unread_file(run_id);
        if kept.sent.is_empty() && kept.queued.is_empty() {
            let _ = keep(&file, None, false);
            return;
        }
        // Without the directory `keep` fails too, and makes up for both later.
        let _ = private_dir(&self.sup.run_dir(run_id));
        if let Err(e) = keep_json(&file, kept, false) {
            tracing::warn!(run_id, error = %e, "unread messages not kept for a restart");
        }
    }

    /// Whether the daemon's own stop ended this run, and not its work being done: the next daemon
    /// resumes it, and gives it what is on disk from here on.
    pub(super) fn leave_for_next(&self, run_id: &str) -> bool {
        let mut st = lock(&self.st);
        let left = st.shutdown_stops.remove(run_id) && !st.finishing.contains(run_id);
        if left {
            st.left_for_next.insert(run_id.to_owned());
        }
        left
    }

    pub(super) fn queue(&self, run_id: &str, messages: Vec<Queued>) {
        if messages.is_empty() {
            return;
        }
        let mut st = lock(&self.st);
        st.queued
            .entry(run_id.to_owned())
            .or_default()
            .extend(messages);
        self.save_unread(&st, run_id);
    }

    /// Adds `m` to what Captain's run left when its process ended: the next session gets it.
    pub(super) fn leave_with(&self, run_id: &str, m: Queued) {
        let _st = lock(&self.st);
        let mut left = self.kept(run_id).unwrap_or_default();
        left.queued.push(m);
        if let Err(e) = keep_json(&self.unread_file(run_id), &left, false) {
            tracing::warn!(run_id, error = %e, "a message to Quoll waits for the disk");
        }
    }

    /// `run_id` starts with this message in its first prompt. A daemon that dies before the agent
    /// has that prompt leaves the words to the next one, which resumes the session without them
    /// (exploratory LD94, 12/24).
    pub(super) fn opens_with(&self, run_id: &str, text: &str, origin: Origin) {
        let mut st = lock(&self.st);
        st.unread.entry(run_id.to_owned()).or_default().push(Sent {
            message: Queued {
                text: text.to_owned(),
                msg_id: uuid_v4(),
                origin,
            },
            at: self.rt.clock.now_iso(),
            busy: false,
            stage: Stage::Opening,
        });
        self.save_unread(&st, run_id);
    }

    /// The run of [`Self::opens_with`] was not recorded after all.
    pub(super) fn never_opened(&self, run_id: &str) {
        let mut st = lock(&self.st);
        st.drop_sent(run_id, |_| true);
        self.save_unread(&st, run_id);
    }

    /// The message is on its way to the agent; before it is sent, as the agent may be faster.
    pub(super) fn sending(&self, st: &mut State, run_id: &str, m: &Queued, busy: bool) {
        let sent = st.unread.entry(run_id.to_owned()).or_default();
        if let Some(s) = sent.iter_mut().find(|s| s.message.msg_id == m.msg_id) {
            s.busy = busy;
            return;
        }
        sent.push(Sent {
            message: m.clone(),
            at: self.rt.clock.now_iso(),
            busy,
            stage: Stage::Sending,
        });
    }

    /// `delivered`: the agent has it, and may read it later. Else it is no longer on its way.
    pub(super) fn sent(&self, run_id: &str, msg_id: &str, delivered: bool) {
        let mut st = lock(&self.st);
        if delivered {
            let v = st.unread.get_mut(run_id).into_iter().flatten();
            for s in v.filter(|s| s.message.msg_id == msg_id && s.stage == Stage::Sending) {
                s.stage = Stage::Delivered;
            }
        } else {
            st.drop_sent(run_id, |s| s.message.msg_id == msg_id);
        }
        self.save_unread(&st, run_id);
    }

    /// The turn to type into this run's terminal, once the agent has submitted what was typed
    /// before. Two messages it reads from its terminal at once become one, without so much as a
    /// space between them (2.1.355, Mac mini 12/22).
    pub(super) async fn one_at_a_time(&self, run_id: &str) -> OwnedMutexGuard<Option<String>> {
        let typing = Arc::clone(lock(&self.st).typing.entry(run_id.to_owned()).or_default());
        let last = typing.lock_owned().await;
        let submitted = async {
            while lock(&self.st).unread.get(run_id).is_some_and(|v| {
                v.iter().any(|s| {
                    Some(&s.message.msg_id) == last.as_ref() && s.stage == Stage::Delivered
                })
            }) {
                tokio::time::sleep(SUBMIT_POLL).await;
            }
        };
        let _ = tokio::time::timeout(SUBMIT_WAIT, submitted).await;
        last
    }

    /// The agent will not use this message: it is not lost words to pass on when the run ends.
    pub fn forget_unread(&self, run_id: &str, text: &str) {
        let gone = |m: &Queued| same_message(&m.text, text) || same_message(text, &m.text);
        let mut st = lock(&self.st);
        st.drop_sent(run_id, |s| gone(&s.message));
        if !st.left_for_captain.contains(run_id) {
            self.save_unread(&st, run_id);
        } else if let Some(mut left) = self.kept(run_id) {
            left.sent.retain(|s| !gone(&s.message));
            left.queued.retain(|m| !gone(m));
            self.write_unread(run_id, &left);
        }
    }

    /// A prompt the agent submitted. Between turns it starts a turn: the messages in it reached the
    /// agent. Mid-turn Claude only queued what was typed (Mac mini r4, #651); a relayed message
    /// has its hook only when it is read (2.1.356).
    pub(super) fn took_input(&self, run_id: &str, prompt: &str, mid_turn: bool) {
        let mut st = lock(&self.st);
        let Some(v) = st.unread.get_mut(run_id) else {
            return;
        };
        for s in v.iter_mut() {
            if same_message(prompt, &s.message.text) {
                s.stage = Stage::InQueue;
                s.busy |= mid_turn;
            }
        }
        st.drop_sent(run_id, |s| {
            s.stage == Stage::InQueue && (!mid_turn || s.message.origin != Origin::User)
        });
        self.save_unread(&st, run_id);
    }

    /// Which of these messages the agent had read when its last turn ended, by its session log:
    /// Claude takes them in at each step, also at one whose command a hook refused, which nothing
    /// announces, and starts a turn with all that wait.
    pub async fn read_by_last_answer(&self, run_id: &str, texts: Vec<String>) -> Vec<String> {
        let Ok(run) = self.get(run_id) else {
            return Vec::new();
        };
        let (log, _) = self.log_tail(&run, None).await;
        tokio::task::spawn_blocking(move || recall::read_before_last_answer(&log, &texts))
            .await
            .unwrap_or_default()
    }

    /// At work on a message out of its queue, a turn no hook announces: the run still reads idle,
    /// and what is typed now waits as it does in any other turn. Taken for the start of a turn, it
    /// was forgotten when the daemon went away before its answer (exploratory I108, 12/24).
    pub(super) fn on_its_queue(&self, run: &Run) -> bool {
        if run.state != RunState::Idle || run.agent_status != Some(AgentStatus::Working) {
            return false;
        }
        let st = lock(&self.st);
        !st.rested.contains(&run.id)
            && st.unread.get(&run.id).is_some_and(|v| {
                v.iter().any(|s| {
                    s.message.origin == Origin::User
                        && s.busy
                        && matches!(s.stage, Stage::InQueue | Stage::Used)
                })
            })
    }

    /// A turn ended: what was sent before it is read, and Claude starts on its queue. That gives
    /// each message a turn of its own, so its log says which ones still wait.
    pub(super) fn queue_used(&self, run_id: &str) {
        {
            let mut st = lock(&self.st);
            st.rested.remove(run_id);
            if !st.unread.contains_key(run_id) {
                return;
            }
            st.drop_sent(run_id, |s| s.stage != Stage::Sending && !s.busy);
            for s in st.unread.get_mut(run_id).into_iter().flatten() {
                if s.stage == Stage::InQueue {
                    s.stage = Stage::Used;
                }
            }
            self.save_unread(&st, run_id);
        }
        let Some(me) = self.me() else { return };
        let id = run_id.to_owned();
        tokio::spawn(async move {
            tokio::time::sleep(TAKEN_LOG_LAG).await;
            let Ok(run) = me.get(&id) else { return };
            let (log, _) = me.log_tail(&run, None).await;
            // Not under the lock: a long log takes a while to read, and everything about runs
            // waits for that lock.
            let Some(sent) = lock(&me.st).unread.get(&id).cloned() else {
                return;
            };
            let reader = Arc::clone(&me);
            let read = move || reader.states_of(&run, &log, &sent);
            let Ok(states) = tokio::task::spawn_blocking(read).await else {
                return;
            };
            let mut st = lock(&me.st);
            st.drop_sent(&id, |s| {
                let state = states.get(&s.message.msg_id);
                state.is_some_and(|state| dealt_with(s, *state, true))
            });
            // Behind another message in the queue: not read before a later turn's end.
            for s in st.unread.get_mut(&id).into_iter().flatten() {
                if s.stage == Stage::Used
                    && states.get(&s.message.msg_id) == Some(&InputState::Queued)
                {
                    s.stage = Stage::InQueue;
                }
            }
            me.save_unread(&st, &id);
        });
    }

    /// Where each of these messages is, by the agent's session log.
    fn states_of(&self, run: &Run, log: &str, sent: &[Sent]) -> HashMap<String, InputState> {
        let Ok(adapter) = self.adapter(&run.adapter) else {
            return HashMap::new();
        };
        let of: Vec<(&str, &str)> = sent
            .iter()
            .map(|s| (s.message.text.as_str(), s.at.as_str()))
            .collect();
        let ids = sent.iter().map(|s| s.message.msg_id.clone());
        ids.zip(adapter.message_states(log, &of)).collect()
    }

    /// What a run that ended had been given and not read, for the run started in its place.
    pub(super) fn take_unread(&self, run_id: &str) -> Vec<Queued> {
        lock(&self.st)
            .unread
            .remove(run_id)
            .unwrap_or_default()
            .into_iter()
            // One not delivered yet is still in the hands of `deliver`.
            .filter(|s| matches!(s.stage, Stage::Delivered | Stage::InQueue))
            .map(|s| s.message)
            .collect()
    }

    fn kept(&self, run_id: &str) -> Option<Kept> {
        let text = kept(&self.unread_file(run_id)).ok()?;
        serde_json::from_slice(&text)
            .inspect_err(|e| tracing::warn!(run_id, error = %e, "unread messages cannot be read"))
            .ok()
    }

    /// The texts Captain's ended run may not have dealt with, oldest first.
    pub fn maybe_unread(&self, run_id: &str) -> Vec<String> {
        let kept = self.kept(run_id).unwrap_or_default();
        let sent = kept.sent.into_iter().map(|s| s.message);
        sent.chain(kept.queued).map(|m| m.text).collect()
    }

    /// The person's words that Captain's ended run never had as a prompt, oldest first: no hook
    /// told the chat of them.
    pub fn never_taken(&self, run_id: &str) -> Vec<String> {
        let kept = self.kept(run_id).unwrap_or_default();
        let sent = kept.sent.into_iter().filter(|s| !s.taken());
        persons(sent.map(|s| s.message).chain(kept.queued)).collect()
    }

    /// The person's words that Captain's ended run took into its queue and had not read when it
    /// ended, oldest first.
    pub async fn left_in_queue(&self, run: &Run) -> Vec<String> {
        let mut kept = self.kept(&run.id).unwrap_or_default();
        kept.sent.retain(Sent::taken);
        kept.queued.clear();
        persons(self.not_read(run, kept, true).await).collect()
    }

    /// What `run`, which an earlier daemon ran, had not read when that daemon stopped.
    pub(super) async fn left_unread(&self, run: &Run, idle: bool) -> Vec<Queued> {
        match self.kept(&run.id) {
            Some(kept) => self.not_read(run, kept, idle).await,
            None => Vec::new(),
        }
    }

    async fn not_read(&self, run: &Run, kept: Kept, idle: bool) -> Vec<Queued> {
        let (log, _) = self.log_tail(run, None).await;
        let states = self.states_of(run, &log, &kept.sent);
        let state = |s: &Sent| {
            let known = states.get(&s.message.msg_id);
            known.copied().unwrap_or(InputState::Unknown)
        };
        let left: Vec<Queued> = kept
            .sent
            .into_iter()
            .filter(|s| !dealt_with(s, state(s), idle))
            .map(|s| s.message)
            .chain(kept.queued)
            .collect();
        if !left.is_empty() {
            tracing::info!(run_id = run.id, n = left.len(), "messages it had not read");
        }
        left
    }

    /// `messages` are with another run now, or with Captain.
    pub(super) fn passed_on(&self, run_id: &str) {
        let _ = std::fs::remove_file(self.unread_file(run_id));
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use captain_core::RunRole;

    use super::*;
    use crate::config::DaemonConfig;
    use crate::domains::runs::{RunsOptions, default_adapters};
    use crate::supervisor::ExitInfo;
    use crate::supervisor::backend::MuxBackend;
    use crate::testkit::{live_run, runtime_at, store};

    const ENDED: ExitInfo = ExitInfo {
        exit_code: Some(0),
        signal: None,
        stopped_by_us: true,
    };

    fn message(text: &str) -> Queued {
        Queued {
            text: text.to_owned(),
            msg_id: uuid_v4(),
            origin: Origin::User,
        }
    }

    /// The fresh session heard that nothing new had arrived: a flush that found the run gone kept
    /// its empty list over the words that were left.
    #[tokio::test]
    async fn what_still_sends_as_quoll_ends_leaves_the_messages_for_the_next_session() {
        let dir = tempfile::tempdir().unwrap();
        let rt = runtime_at(dir.path());
        let store = store(&rt);
        let vars = [
            ("CAPTAIN_HOME", dir.path().to_str().unwrap()),
            ("CAPTAIN_TEST", "1"),
        ]
        .map(|(k, v)| (k.to_owned(), v.to_owned()));
        let cfg = DaemonConfig::from_vars(vars.to_vec(), dir.path()).unwrap();
        let opts = RunsOptions::from_config(&cfg, BTreeMap::new());
        let backend = Arc::new(MuxBackend);
        let runs = Runs::new(rt, store.clone(), None, default_adapters(), backend, opts);
        let id = live_run(&store, None, RunRole::Captain).id;
        let (first, second) = (message("a second thought"), message("Tailscale then"));
        {
            let mut st = lock(&runs.st);
            runs.sending(&mut st, &id, &first, false);
            runs.sending(&mut st, &id, &second, false);
            runs.save_unread(&st, &id);
        }

        runs.on_exited(&id, ENDED);
        runs.sent(&id, &first.msg_id, true);
        assert!(runs.take_queued(&id).is_empty());
        assert_eq!(
            runs.never_taken(&id),
            ["a second thought", "Tailscale then"]
        );

        // The next session has the first.
        runs.forget_unread(&id, "a second thought");
        assert_eq!(runs.never_taken(&id), ["Tailscale then"]);
        runs.forget_unread(&id, "Tailscale then");
        assert!(!runs.unread_file(&id).exists());
    }
}
