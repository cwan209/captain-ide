//! Turn assembly for the dock (§11, TS `domains/captain/chat.ts`): which turn each of Captain's
//! neutral events belongs to. Deterministic and agent-neutral: it reads only [`AgentEvent`].
//!
//! Inputs are written in order and answered in order. A message written while Captain works may be
//! merged into the running turn (spike §3); its `user_input` then says `midTurn` and the running
//! turn answers both. Stream text and hooks travel separate paths, so the head of the queue is the
//! fallback whenever an event arrives before the `user_input` that starts its turn.

mod typed_ahead;

use std::collections::HashSet;

use captain_adapters::AgentEvent;
use captain_core::{CaptainMessageKind, Origin};

/// A dock row to record; the service writes it through core.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatRow {
    pub turn_id: String,
    pub origin: Origin,
    pub kind: CaptainMessageKind,
    pub body: String,
    pub ok: Option<bool>,
}

/// Unanswered turns carried across a restart ([`Chat::waiting`]).
#[derive(Debug, Default)]
pub struct Waiting(Vec<Turn>);

impl Waiting {
    /// Without what only the daemon or an unknown hand typed there: nobody waits for that.
    #[must_use]
    pub fn sent(mut self) -> Self {
        self.0
            .retain(|t| t.text.is_some() || t.origin == Origin::User);
        self
    }

    /// The person's `text`, which is in the chat as turn `id` already.
    pub fn add(&mut self, id: &str, text: &str) {
        self.0.push(Turn {
            id: id.to_owned(),
            origin: Origin::User,
            wire: text.to_owned(),
            text: Some(text.to_owned()),
            texts: HashSet::new(),
            shared: false,
        });
    }

    /// Turn id, sender and wire text of each, oldest first.
    pub fn each(&self) -> impl Iterator<Item = (&str, Origin, &str)> {
        self.0
            .iter()
            .map(|t| (t.id.as_str(), t.origin, t.wire.as_str()))
    }
}

#[derive(Debug, Clone)]
struct Turn {
    id: String,
    origin: Origin,
    /// The text as written to Captain (tagged), to recognise its `user_input` event.
    wire: String,
    /// As the sender wrote it; `None` for a turn typed in the terminal.
    text: Option<String>,
    /// Assistant texts already recorded, so `turn_ended`'s last message isn't recorded twice.
    texts: HashSet<String>,
    /// Another message of the person's went into this turn, so which of them its work is for is
    /// not known.
    shared: bool,
}

impl ChatRow {
    /// The person's words that no turn stands for yet.
    #[must_use]
    pub fn persons(text: &str) -> Self {
        let id = new_turn_id();
        row(&id, Origin::User, CaptainMessageKind::UserText, text, None)
    }
}

/// An input written through the dock that Captain has not answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pending {
    pub origin: Origin,
    pub text: String,
}

/// Tag non-person input so Captain knows who is speaking (§11; the role prompt explains the tags).
#[must_use]
pub fn wire_text(origin: Origin, text: &str) -> String {
    match origin {
        Origin::Agent => format!("[agent] {text}"),
        Origin::System => format!("[system] {text}"),
        Origin::User | Origin::CaptainSay => text.to_owned(),
    }
}

fn new_turn_id() -> String {
    let hex: String = captain_protocol::Id::new(captain_protocol::IdKind::CaptainMessage)
        .as_str()
        .split_once('_')
        .map_or_else(String::new, |(_, h)| h.to_owned());
    if hex.len() < 32 {
        return hex;
    }
    format!(
        "{}-{}-{}-{}-{}",
        &hex[0..8],
        &hex[8..12],
        &hex[12..16],
        &hex[16..20],
        &hex[20..32]
    )
}

#[derive(Debug, Default)]
pub struct Chat {
    pending: Vec<Turn>,
    /// Index-free: the current turn is kept by id; it may also sit in `pending`.
    current: Option<Turn>,
    /// Last answer of the last closed turn: a stream copy arriving after Stop is not a new turn.
    last_answer: Option<String>,
    ahead: typed_ahead::TypedAhead,
    /// The turn Captain last created tasks in, and those tasks.
    made: (String, HashSet<String>),
    /// The same for tasks that stood already and that Captain changed or passed something on to.
    changed: (String, HashSet<String>),
}

/// The person's message a new task comes from.
#[derive(Debug, PartialEq, Eq)]
pub struct Cause {
    pub turn_id: String,
    /// Messages the person sent after it. Only while Captain has read none of them is it certain
    /// that the task is not for one of those.
    pub later: Vec<String>,
}

impl Chat {
    /// Captain created a task: from which message of the person's, when there is no doubt. A
    /// subtask of a task made in the same turn is part of that one and has no cause of its own.
    pub fn made(&mut self, task_id: &str, parent: Option<&str>) -> Option<Cause> {
        let (turn, _) = self.active_key()?;
        if self.made.0 != turn {
            self.made = (turn, HashSet::new());
        }
        let part = parent.is_some_and(|p| self.made.1.contains(p));
        self.made.1.insert(task_id.to_owned());
        if part {
            return None;
        }
        self.cause()
    }

    /// Captain changed a task that stood already, or passed something on to its agent: from which
    /// message of the person's. Once a turn, and not for a task made in it.
    pub fn changed(&mut self, task_id: &str) -> Option<Cause> {
        let (turn, _) = self.active_key()?;
        if self.made.0 == turn && self.made.1.contains(task_id) {
            return None;
        }
        if self.changed.0 != turn {
            self.changed = (turn, HashSet::new());
        }
        let cause = self.cause()?;
        self.changed.1.insert(task_id.to_owned()).then_some(cause)
    }

    /// The person's message that what Captain does now comes from, when there is no doubt.
    fn cause(&self) -> Option<Cause> {
        let person = |t: &&Turn| t.origin == Origin::User;
        let Some(c) = &self.current else {
            // A message that waited in Claude's queue starts its turn unannounced. With others
            // waiting, one of them may have gone into an earlier answer: which it is, is a guess.
            let [only] = self.pending.as_slice() else {
                return None;
            };
            return person(&only).then(|| Cause {
                turn_id: only.id.clone(),
                later: Vec::new(),
            });
        };
        if !person(&c) || c.shared {
            return None;
        }
        let after = self.pending.iter().position(|t| t.id == c.id);
        let later = &self.pending[after.map_or(0, |i| i + 1)..];
        Some(Cause {
            turn_id: c.id.clone(),
            later: later
                .iter()
                .filter(person)
                .map(|t| t.wire.clone())
                .collect(),
        })
    }

    /// An input about to be written to Captain: its turn id, the wire text and the row to record.
    /// `extra` goes to Captain only, after the text (the task-sizing skill); the row shows the
    /// text alone.
    pub fn input(
        &mut self,
        origin: Origin,
        text: &str,
        extra: Option<&str>,
    ) -> (String, String, ChatRow) {
        let said = wire_text(origin, text);
        let wire = match extra {
            Some(x) => format!("{said}\n\n{x}"),
            None => said,
        };
        let turn = Turn {
            id: new_turn_id(),
            origin,
            wire: wire.clone(),
            text: Some(text.to_owned()),
            texts: HashSet::new(),
            shared: false,
        };
        let id = turn.id.clone();
        self.pending.push(turn);
        let row = ChatRow {
            turn_id: id.clone(),
            origin,
            kind: CaptainMessageKind::UserText,
            body: text.to_owned(),
            ok: None,
        };
        (id, wire, row)
    }

    fn current_is_pending(&self) -> bool {
        self.current
            .as_ref()
            .is_some_and(|c| self.pending.iter().any(|t| t.id == c.id))
    }

    /// Inputs written but not yet answered.
    #[must_use]
    pub fn pending_turns(&self) -> usize {
        self.pending.len() + usize::from(self.current.is_some() && !self.current_is_pending())
    }

    /// The turn a `capi captain say` belongs to: the one Captain is working on, if any.
    pub fn say_turn(&self) -> String {
        self.current
            .as_ref()
            .or_else(|| self.pending.first())
            .map_or_else(new_turn_id, |t| t.id.clone())
    }

    /// Inputs written through the dock that Captain has not answered yet, oldest first.
    #[must_use]
    pub fn unanswered(&self) -> Vec<Pending> {
        let mut turns: Vec<&Turn> = Vec::new();
        if let Some(c) = &self.current
            && !self.current_is_pending()
        {
            turns.push(c);
        }
        turns.extend(self.pending.iter());
        turns
            .into_iter()
            .filter_map(|t| {
                t.text.as_ref().map(|text| Pending {
                    origin: t.origin,
                    text: text.clone(),
                })
            })
            .collect()
    }

    /// Inputs written but not answered, kept whole (ids, wire text) so a restart that writes the
    /// same prompt again answers them under their own turns: see [`Self::rewait`].
    #[must_use]
    pub fn waiting(&self) -> Waiting {
        let mut turns: Vec<Turn> = Vec::new();
        if let Some(c) = &self.current
            && !self.current_is_pending()
        {
            turns.push(c.clone());
        }
        turns.extend(self.ahead().cloned());
        turns.extend(self.pending.iter().cloned());
        Waiting(turns)
    }

    /// After a [`Self::reset`] for a restart that sends the same prompt (the trust card's yes,
    /// #699): without its turn the prompt read as an unknown input and showed twice, the
    /// task-sizing skill appended, as the person's words (Mac mini 12/21).
    pub fn rewait(&mut self, w: Waiting) {
        self.pending.extend(w.0);
    }

    /// A [`Self::reset`] for a fresh session that is started with `wire` again: that turn waits on.
    pub fn reset_but(&mut self, wire: &str) {
        let again = self.pending.iter().find(|t| t.wire == wire).cloned();
        self.reset();
        self.pending.extend(again);
    }

    /// A message taken back before Captain got it: nothing will answer it.
    pub fn take_back(&mut self, wire: &str) -> Option<String> {
        match self.pending.iter().rposition(|t| t.wire == wire) {
            Some(i) => Some(self.pending.remove(i).id),
            None => self.take_back_ahead(wire),
        }
    }

    /// A message that goes to Captain a second time (pulled out of its queue with the one taken
    /// back): already in the history, so its prompt records no second row.
    pub fn send_again(&mut self, wire: &str) {
        self.pending.push(Turn {
            id: new_turn_id(),
            origin: Origin::User,
            wire: wire.to_owned(),
            text: Some(wire.to_owned()),
            texts: HashSet::new(),
            shared: false,
        });
    }

    /// Captain's process went away: nothing pending will be answered by it.
    pub fn reset(&mut self) {
        self.pending.clear();
        self.current = None;
        self.ahead = typed_ahead::TypedAhead::default();
        self.last_answer = None;
    }

    pub fn on_event(&mut self, ev: &AgentEvent) -> Vec<ChatRow> {
        match ev {
            AgentEvent::UserInput {
                text,
                mid_turn,
                origin,
                ..
            } => self.user_input(text, *mid_turn, *origin),
            AgentEvent::AssistantText { text } => {
                if self.last_answer.as_deref() != Some(text) {
                    self.go_on_unannounced();
                }
                let Some((id, origin)) = self.active_key() else {
                    if self.last_answer.as_deref() == Some(text) {
                        return Vec::new();
                    }
                    return self.spontaneous(CaptainMessageKind::AssistantText, text);
                };
                self.with_active(|t| {
                    t.texts.insert(text.clone());
                });
                vec![row(
                    &id,
                    origin,
                    CaptainMessageKind::AssistantText,
                    text,
                    None,
                )]
            }
            AgentEvent::ToolCall {
                name, summary, ok, ..
            } => {
                self.go_on_unannounced();
                self.step_ended();
                let body = if summary.is_empty() { name } else { summary };
                let (id, origin) = self
                    .active_key()
                    .unwrap_or_else(|| self.new_turn(Origin::System));
                vec![row(&id, origin, CaptainMessageKind::ToolCall, body, *ok)]
            }
            AgentEvent::TurnEnded { last_message, .. } => {
                let mut rows = Vec::new();
                let last = last_message.as_deref().filter(|s| !s.is_empty());
                if last.is_some() && self.last_answer.as_deref() != last {
                    self.go_on_unannounced();
                }
                match self.active_key() {
                    None => {
                        if let Some(l) = last
                            && self.last_answer.as_deref() != Some(l)
                        {
                            rows.extend(self.spontaneous(CaptainMessageKind::AssistantText, l));
                        }
                    }
                    Some((id, origin)) => {
                        let seen = self.with_active(|t| last.is_some_and(|l| t.texts.contains(l)));
                        if let Some(l) = last
                            && !seen.unwrap_or(false)
                        {
                            // Interactive runs (Captain in a terminal) only report the final reply.
                            rows.push(row(&id, origin, CaptainMessageKind::AssistantText, l, None));
                        }
                    }
                }
                self.close_active();
                self.last_answer.clone_from(last_message);
                rows
            }
            AgentEvent::Interrupted => {
                let Some((id, origin)) = self.active_key() else {
                    return Vec::new();
                };
                self.close_active();
                vec![row(
                    &id,
                    origin,
                    CaptainMessageKind::Event,
                    "interrupted",
                    None,
                )]
            }
            AgentEvent::Error { kind, message, .. } => {
                let kind = serde_json::to_value(kind)
                    .ok()
                    .and_then(|v| v.as_str().map(str::to_owned))
                    .unwrap_or_default();
                let body = format!("error ({kind}): {message}");
                match self.active_key() {
                    None => self.spontaneous(CaptainMessageKind::Event, &body),
                    Some((id, origin)) => {
                        vec![row(&id, origin, CaptainMessageKind::Event, &body, None)]
                    }
                }
            }
            // A permission prompt (auto after repeated blocks, a sandbox escape) reaches Needs you
            // through the PermissionRequest hook; a refused call comes back as a failed tool_call.
            AgentEvent::NeedsApproval { .. }
            | AgentEvent::SessionStarted { .. }
            | AgentEvent::TurnStarted
            | AgentEvent::Blocked { .. }
            | AgentEvent::SessionEnded { .. }
            | AgentEvent::LimitUsedUp { .. }
            | AgentEvent::Usage { .. } => Vec::new(),
        }
    }

    /// `from`: whose words the run says these are, `None` for nobody's it knows.
    fn user_input(
        &mut self,
        text: &str,
        mid_turn: bool,
        from: Option<captain_adapters::Origin>,
    ) -> Vec<ChatRow> {
        if mid_turn {
            self.go_on_unannounced();
        }
        let mid_turn = mid_turn || self.during_unannounced();
        // A fresh session's first message may carry the checkpoint brief in front of it.
        if let Some(i) = self
            .pending
            .iter()
            .position(|t| t.wire == text || text.ends_with(&format!("\n\n{}", t.wire)))
        {
            let id = self.pending[i].id.clone();
            return self.started(&[id], mid_turn);
        }
        // Several inputs that queued up while Captain worked can reach it as one prompt (joined,
        // or wrapped as a queued message). Recording that prompt as the person's turn put agent
        // and daemon messages in the dock as "you" (#194): match the inputs it carries instead.
        let carried: Vec<String> = self
            .pending
            .iter()
            .filter(|t| !t.wire.is_empty() && text.contains(&t.wire))
            .map(|t| t.id.clone())
            .collect();
        if !carried.is_empty() {
            return self.started(&carried, mid_turn);
        }
        // Typed into Captain's terminal, or written by someone else (`runs/service/written.rs`). Only the daemon writes the
        // tags, so a tagged prompt is an agent's or the daemon's even when it matches no input.
        let (origin, body) = if let Some(rest) = text.strip_prefix("[agent] ") {
            (Origin::Agent, rest)
        } else if let Some(rest) = text.strip_prefix("[system] ") {
            (Origin::System, rest)
        } else if captain_protocol::renamed(text).starts_with("[Quoll] ") {
            // What `asks.rs` and others tell any run. It stood in the chat as the person's own
            // words, commands and all, with an "ok" below (real use, 12/23).
            (Origin::System, text)
        } else if from == Some(captain_adapters::Origin::User) {
            (Origin::User, text)
        } else {
            // A scheduled task of the person's own Claude setup fired in Captain's session and
            // stood in the chat as their words (real use, 12/24).
            (Origin::System, text)
        };
        let turn = Turn {
            id: new_turn_id(),
            origin,
            wire: text.to_owned(),
            text: None,
            texts: HashSet::new(),
            shared: false,
        };
        let id = turn.id.clone();
        match &mut self.current {
            Some(c) if mid_turn => {
                c.shared |= origin == Origin::User;
                if origin == Origin::User {
                    self.typed_ahead(turn);
                }
            }
            _ => self.current = Some(turn),
        }
        vec![row(&id, origin, CaptainMessageKind::UserText, body, None)]
    }

    /// Inputs Captain took in one prompt; the person's, if among them, owns the answer.
    fn started(&mut self, ids: &[String], mid_turn: bool) -> Vec<ChatRow> {
        let running = mid_turn && self.current.as_ref().is_some_and(|c| !ids.contains(&c.id));
        let persons = self
            .pending
            .iter()
            .filter(|t| t.origin == Origin::User && ids.contains(&t.id))
            .count();
        let lead: Option<Turn> = if running {
            None
        } else {
            let turns: Vec<&Turn> = self
                .pending
                .iter()
                .filter(|t| ids.contains(&t.id))
                .collect();
            turns
                .iter()
                .find(|t| t.origin == Origin::User)
                .or_else(|| turns.first())
                .map(|t| (*t).clone())
        };
        let lead_id = lead.as_ref().map(|t| t.id.clone());
        if running {
            let typed = self.pending.iter();
            let typed = typed.filter(|t| t.origin == Origin::User && ids.contains(&t.id));
            for t in typed.cloned().collect::<Vec<_>>() {
                self.typed_ahead(t);
            }
        }
        // Merged into the running turn (or into the lead): that turn's answer covers these too.
        self.pending
            .retain(|t| Some(&t.id) == lead_id.as_ref() || !ids.contains(&t.id));
        if let Some(mut lead) = lead {
            lead.shared = persons > 1;
            self.current = Some(lead);
        } else if let Some(c) = &mut self.current {
            c.shared |= persons > 0;
        }
        Vec::new()
    }

    fn active_key(&self) -> Option<(String, Origin)> {
        self.current
            .as_ref()
            .or_else(|| self.pending.first())
            .map(|t| (t.id.clone(), t.origin))
    }

    /// Apply `f` to the active turn, in both places it may live.
    fn with_active<R>(&mut self, mut f: impl FnMut(&mut Turn) -> R) -> Option<R> {
        let (id, _) = self.active_key()?;
        let mut out = None;
        if let Some(c) = self.current.as_mut()
            && c.id == id
        {
            out = Some(f(c));
        }
        if let Some(p) = self.pending.iter_mut().find(|t| t.id == id) {
            let r = f(p);
            out.get_or_insert(r);
        }
        out
    }

    fn close_active(&mut self) {
        if let Some((id, _)) = self.active_key() {
            self.pending.retain(|t| t.id != id);
        }
        self.current = None;
        self.turn_over();
    }

    /// Output nobody asked for (no turn pending): a system turn of its own, open until Stop.
    fn spontaneous(&mut self, kind: CaptainMessageKind, body: &str) -> Vec<ChatRow> {
        let (id, origin) = self.new_turn(Origin::System);
        if kind == CaptainMessageKind::AssistantText
            && let Some(c) = self.current.as_mut()
        {
            c.texts.insert(body.to_owned());
        }
        vec![row(&id, origin, kind, body, None)]
    }

    fn new_turn(&mut self, origin: Origin) -> (String, Origin) {
        let turn = Turn {
            id: new_turn_id(),
            origin,
            wire: String::new(),
            text: None,
            texts: HashSet::new(),
            shared: false,
        };
        let id = turn.id.clone();
        // Later output of the same unprompted stretch joins it instead of starting a turn each.
        self.current = Some(turn);
        (id, origin)
    }
}

fn row(
    turn_id: &str,
    origin: Origin,
    kind: CaptainMessageKind,
    body: &str,
    ok: Option<bool>,
) -> ChatRow {
    ChatRow {
        turn_id: turn_id.to_owned(),
        origin,
        kind,
        body: body.to_owned(),
        ok,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(t: &str) -> AgentEvent {
        AgentEvent::AssistantText { text: t.into() }
    }

    fn input(t: &str, mid: bool) -> AgentEvent {
        AgentEvent::UserInput {
            text: t.into(),
            msg_id: None,
            mid_turn: mid,
            origin: None,
        }
    }

    fn ended(last: Option<&str>) -> AgentEvent {
        AgentEvent::TurnEnded {
            last_message: last.map(str::to_owned),
            background_work: false,
        }
    }

    #[test]
    fn a_task_comes_from_a_message_only_when_there_is_no_doubt() {
        let cause = |turn: &str, later: &[&str]| {
            Some(Cause {
                turn_id: turn.into(),
                later: later.iter().map(|s| (*s).to_owned()).collect(),
            })
        };
        let mut c = Chat::default();
        assert_eq!(c.made("t_0", None), None);
        let (fix, wire, _) = c.input(Origin::User, "fix login", None);
        c.on_event(&input(&wire, false));
        assert_eq!(c.made("t_1", None), cause(&fix, &[]));
        assert_eq!(c.made("t_2", Some("t_1")), None, "part of t_1");
        assert_eq!(c.made("t_3", Some("t_old")), cause(&fix, &[]));
        assert_eq!(c.changed("t_3"), None, "made in this turn");
        assert_eq!(c.changed("t_old"), cause(&fix, &[]));
        assert_eq!(c.changed("t_old"), None, "once");
        // The next one waits: Captain may have read it already.
        let (next, wire, _) = c.input(Origin::User, "and the tests", None);
        assert_eq!(c.made("t_4", None), cause(&fix, &["and the tests"]));
        c.on_event(&ended(Some("Started.")));
        assert_eq!(c.made("t_5", None), cause(&next, &[]), "from the queue");
        c.on_event(&input(&wire, false));
        // Read in the middle of the turn: the task is for either.
        let (_, wire, _) = c.input(Origin::User, "docs too", None);
        c.on_event(&input(&wire, true));
        assert_eq!(c.made("t_6", None), None);
        c.on_event(&ended(None));
        // An agent's news is no message of the person's.
        let (_, wire, _) = c.input(Origin::Agent, "task t_1 is now done", None);
        c.on_event(&input(&wire, false));
        assert_eq!(c.made("t_7", None), None);
        assert_eq!(c.changed("t_1"), None);
    }

    #[test]
    fn answers_go_under_the_turn_that_asked() {
        let mut c = Chat::default();
        let (turn, wire, row0) = c.input(Origin::User, "hi", None);
        assert_eq!(row0.kind, CaptainMessageKind::UserText);
        assert_eq!(c.pending_turns(), 1);
        assert!(c.on_event(&input(&wire, false)).is_empty());
        let answer = c.on_event(&text("hello"));
        assert_eq!(answer[0].turn_id, turn);
        assert_eq!(answer[0].origin, Origin::User);
        // The final message repeats the streamed text: not recorded twice.
        assert!(c.on_event(&ended(Some("hello"))).is_empty());
        assert_eq!(c.pending_turns(), 0);
        // A stream copy after Stop is not a new turn.
        assert!(c.on_event(&text("hello")).is_empty());
    }

    #[test]
    fn agent_input_is_tagged_and_typed_input_gets_its_own_turn() {
        let mut c = Chat::default();
        let (_, wire, _) = c.input(Origin::Agent, "done", None);
        assert_eq!(wire, "[agent] done");
        let rows = c.on_event(&input("[system] from nowhere", false));
        assert_eq!(rows[0].origin, Origin::System);
        assert_eq!(rows[0].body, "from nowhere");
        let ask = "[Quoll] Question a_1 for you from run r_1:\nWhich one?";
        assert_eq!(c.on_event(&input(ask, true))[0].origin, Origin::System);
        // The agent input is still pending.
        assert_eq!(c.unanswered().len(), 1);
    }

    #[test]
    fn a_prompt_nobody_here_wrote_is_not_the_persons() {
        let mut c = Chat::default();
        let stray = "Scheduled check: clean up and push";
        let rows = c.on_event(&input(stray, false));
        assert_eq!(rows[0].origin, Origin::System);
        assert_eq!(c.made("t_1", None), None, "no task comes from it");
        c.on_event(&ended(Some("Did nothing.")));
        let mut typed = input("fix the login", false);
        if let AgentEvent::UserInput { origin, .. } = &mut typed {
            *origin = Some(captain_adapters::Origin::User);
        }
        assert_eq!(c.on_event(&typed)[0].origin, Origin::User);
    }

    #[test]
    fn joined_inputs_go_to_the_persons_turn() {
        let mut c = Chat::default();
        let (_, a, _) = c.input(Origin::Agent, "run ended", None);
        let (user, u, _) = c.input(Origin::User, "what now?", None);
        assert!(c.on_event(&input(&format!("{a}\n{u}"), false)).is_empty());
        let rows = c.on_event(&ended(Some("answer")));
        assert_eq!(rows[0].turn_id, user);
        assert_eq!(c.pending_turns(), 0);
    }

    #[test]
    fn interactive_final_reply_is_recorded_once() {
        let mut c = Chat::default();
        let (turn, wire, _) = c.input(Origin::User, "x", Some("extra"));
        assert!(wire.ends_with("\n\nextra"));
        c.on_event(&input(&format!("brief\n\n{wire}"), false));
        let rows = c.on_event(&ended(Some("final")));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].turn_id, turn);
    }

    #[test]
    fn a_restart_with_the_same_prompt_answers_the_waiting_turn() {
        let mut c = Chat::default();
        let (turn, wire, _) = c.input(Origin::User, "你好", Some("[system] skill"));
        let kept = c.waiting();
        c.reset();
        c.rewait(kept);
        assert!(
            c.on_event(&input(&format!("prime\n\n{wire}"), false))
                .is_empty()
        );
        let rows = c.on_event(&ended(Some("hello")));
        assert_eq!(rows[0].turn_id, turn);
        assert_eq!(c.pending_turns(), 0);
    }

    #[test]
    fn spontaneous_output_is_one_system_turn() {
        let mut c = Chat::default();
        let a = c.on_event(&text("note"));
        let b = c.on_event(&AgentEvent::ToolCall {
            name: "Bash".into(),
            answers: None,
            summary: String::new(),
            ok: Some(true),
            refs: None,
            opened_pr: None,
        });
        assert_eq!(a[0].turn_id, b[0].turn_id);
        assert_eq!(b[0].body, "Bash");
        assert!(c.on_event(&ended(Some("note"))).is_empty());
    }
}
