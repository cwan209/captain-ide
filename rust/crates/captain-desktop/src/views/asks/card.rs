//! One Needs-you card: what an ask says in the person's words and the buttons that answer it, with
//! the same methods the TUI's card calls (`captain-cli` `panel/task/asks.rs`). The view draws it and
//! sends what a button returns; nothing here talks to the daemon.

use serde_json::{Value, json};

use super::buttons::{buttons, said_buttons};
use super::choices::{self, Asked};
use super::daemon_text;
use super::{quiet, verdict, wording};
use crate::store::model::{Ask, Data, Node};
use crate::store::picks;
use crate::views::Call;
use crate::{t, tf};

/// How the daemon marks a command that asks to leave the sandbox (`approval.rs`).
pub(super) const OUTSIDE_SANDBOX: &str = "⚠ OUTSIDE SANDBOX · ";
/// How it marks any other command that asks.
pub(super) const STOPPED: &str = "⚠ NEEDS YOUR YES · ";
/// The daemon ends a permission it can no longer decide in Captain with this line
/// (protocol `ANSWER_IN_TERMINAL`).
pub const ANSWER_IN_TERMINAL: &str = "Answer it in the run's terminal.";

/// Claude's multiple-choice tool. Its permission ask carries the questions as JSON.
const ASK_USER_QUESTION: &str = "AskUserQuestion";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// An agent's tool permission, decided here.
    Permission,
    /// A permission only the agent's terminal can answer: the card takes the terminal over.
    TerminalPermission,
    /// Claude's multiple-choice question (`AskUserQuestion`). The daemon files it as a permission
    /// whose body is the tool's raw JSON; only the run's `agentStatusKind` tells it apart (1.27.0).
    /// Allowing it would not answer it: the choice is made in the agent's terminal.
    TerminalQuestion,
    /// A plan draft waiting for approval: answered on the plan page.
    PlanReview,
    /// An eval is over: its versions are compared and one picked on the task's eval page.
    PickVersion,
    VerifyFail,
    /// A verdict voided because the worktree changed during the check (#304).
    Void,
    /// A run that was going when captaind stopped and did not simply carry on.
    Interrupted,
    /// A run that carried on after a restart: said quietly, not red (#592).
    Note,
    /// A question, a stuck agent, an event: answered in words.
    Question,
    /// A worker stopped twice without handing its task over or asking (#623, #634).
    Handover,
    /// The worker set its task blocked: it could not finish it.
    Blocked,
}

impl Kind {
    #[must_use]
    pub fn of(d: &Data, a: &Ask) -> Self {
        let asks_question = a
            .run_id
            .as_ref()
            .and_then(|r| d.runs.get(r))
            .is_some_and(|r| r.agent_status_kind.as_deref() == Some("question"))
            // The run's status can lag the ask, or be gone once it is answered: the tool's name
            // still says it is a question.
            || a.body.starts_with(ASK_USER_QUESTION);
        match a.kind.as_str() {
            _ if a.is_note() => Self::Note,
            "permission" if asks_question => Self::TerminalQuestion,
            "permission" if a.body.ends_with(ANSWER_IN_TERMINAL) => Self::TerminalPermission,
            "permission" => Self::Permission,
            "plan_review" => Self::PlanReview,
            picks::KIND => Self::PickVersion,
            "verify_fail" => Self::VerifyFail,
            "interrupted" => Self::Interrupted,
            _ if wording::is_void(a) => Self::Void,
            _ if wording::is_blocked(a) => Self::Blocked,
            _ if wording::is_handover(a) => Self::Handover,
            _ => Self::Question,
        }
    }

    /// The card's heading, before the task's name.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Permission | Self::TerminalPermission => t!("要你允许", "Needs your permission"),
            Self::TerminalQuestion => t!("问题，去终端回答", "Question, answer in terminal"),
            Self::PlanReview => t!("计划等你批准", "Plan awaits your approval"),
            Self::PickVersion => t!("评测跑完了，等你选", "Eval done, waits for your pick"),
            Self::VerifyFail => t!("验收没过", "Verification failed"),
            Self::Void => t!("验收作废", "Verification void"),
            Self::Interrupted => t!("重启时中断", "Interrupted by restart"),
            Self::Note => t!("重启后接着跑了", "Resumed after restart"),
            Self::Question => t!("问你", "Asks you"),
            Self::Blocked => t!("任务没完成", "Not done"),
            Self::Handover => t!("agent 停下来了", "The agent stopped"),
        }
    }
}

/// A daemon call a button makes; `label` names it in the notice that reports how it went.
#[derive(Debug, Clone, PartialEq)]
pub struct Send {
    pub label: String,
    pub call: Call,
    /// Made once `call` went through: closes the ask the call answered without a word.
    pub after: Option<Call>,
}

pub(super) fn send(label: impl Into<String>, method: &'static str, params: Value) -> Send {
    Send {
        label: label.into(),
        call: Call::new(method, params),
        after: None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKind {
    /// Deny a permission; the text is the reason, and may be empty.
    Deny,
    Answer,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Act {
    Call(Send),
    /// Open the card's input; what is typed goes through [`submit`].
    Text(TextKind),
    /// `run.takeover`, then put the keyboard in the task's terminal, where the dialog waits.
    TakeOver {
        run: String,
        task: String,
    },
    OpenPlan(String),
    OpenEval(String),
    OpenResult(String),
    OpenTask(String),
    OpenConnectors,
    Copy(String),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Button {
    pub label: String,
    pub act: Act,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Card {
    pub ask_id: String,
    pub task_id: Option<String>,
    pub kind: Kind,
    /// The heading: the kind's, or what went wrong on one of the daemon's own cards.
    pub label: &'static str,
    /// The task's name; an ask outside any task is Captain's.
    pub title: String,
    /// The main task and the parents above the task, outermost first (empty on a main task).
    pub path: Vec<String>,
    /// Which version of an eval asks, `#1 haiku`: two of one task had the same card.
    pub version: Option<String>,
    pub body: Vec<String>,
    /// An agent's question, taken apart; drawn instead of the body.
    pub asked: Option<Asked>,
    /// A failed check, criterion by criterion.
    pub checks: Vec<verdict::Check>,
    /// What a permission runs, short; under the body.
    pub command: String,
    /// It runs outside the sandbox.
    pub outside: bool,
    /// The evidence, a whole command or git's own words: folded until clicked.
    pub details: String,
    pub buttons: Vec<Button>,
}

/// Every open card, tree by tree in the daemon's order, then the asks outside any tree; notes
/// last, under what waits on the person.
#[must_use]
pub fn cards(d: &Data) -> Vec<Card> {
    d.asks().chain(d.notes()).map(|a| card(d, a)).collect()
}

#[must_use]
pub fn card(d: &Data, a: &Ask) -> Card {
    let a = &*quiet::without_trial(a);
    let kind = Kind::of(d, a);
    let node = a.task_id.as_deref().and_then(|t| d.node(t));
    let said = daemon_text::said(a);
    let asked = (kind == Kind::Question && said.is_none())
        .then(|| choices::read(&body(a, kind).concat()))
        .flatten();
    let buttons = match &said {
        Some(s) => said_buttons(d, a, s, node),
        None => buttons(d, a, kind, node, asked.as_ref()),
    };
    let stopped = d.stopped_after(a).filter(|_| kind == Kind::VerifyFail);
    let report = (kind == Kind::VerifyFail && said.is_none()).then(|| verdict::read(&a.body));
    let label = match (&said, &report) {
        (Some(s), _) => s.label,
        (_, Some(r)) if r.unread => t!("没法验收", "Couldn't check"),
        (_, Some(r)) if r.unsure => t!("没法全部验收", "Couldn't check everything"),
        _ => kind.label(),
    };
    let daemons = said.is_some() || kind == Kind::Interrupted;
    let shown = said
        .map(|s| vec![daemon_text::laid_out(&s.text)])
        .or_else(|| report.as_ref().map(|r| lead(r, a, stopped.is_some())))
        .unwrap_or_else(|| body(a, kind));
    let mut report = report.unwrap_or_default();
    let mut buttons = buttons;
    let (shown, wish) = quiet::shorten(a, kind, daemons, shown, &mut report.details);
    if let Some(s) = stopped {
        let words = tf!(
            "worker 最后说：\n{}",
            "The worker's last words:\n{}",
            wording::last_words(s)
        );
        report.details = if report.details.is_empty() {
            words
        } else {
            format!("{words}\n\n{}", report.details)
        };
        for b in &mut buttons {
            if let Act::Call(call) = &mut b.act {
                closes_stopped(call, s);
            }
        }
    }
    Card {
        ask_id: a.id.clone(),
        task_id: a.task_id.clone(),
        kind,
        label: asker(d, a, kind).unwrap_or(label),
        title: node.map_or_else(|| "Quoll".to_owned(), |n| n.title.clone()),
        path: node.map(|n| path(d, n)).unwrap_or_default(),
        version: quiet::version(d, a),
        body: shown,
        asked,
        checks: report.checks,
        command: wish.command,
        outside: wish.outside,
        details: report.details,
        buttons,
    }
}

/// Who asks, on an agent's own question: "asks you" alone left it open (Luke 12/22).
fn asker(d: &Data, a: &Ask, kind: Kind) -> Option<&'static str> {
    if kind != Kind::Question || a.kind != "question" {
        return None;
    }
    if a.goes_on_with.is_some() {
        return Some(t!("问你，不耽误干活", "Asks you, work goes on"));
    }
    if a.author == "captain" {
        return Some(t!("Quoll 问你", "Quoll asks you"));
    }
    let run = d.runs.get(a.run_id.as_ref()?)?;
    (run.role == "leader").then(|| t!("负责人问你", "The leader asks you"))
}

impl Card {
    /// The answers in the question's text that no button offers.
    #[must_use]
    pub fn listed(&self) -> Vec<String> {
        let choices = self.asked.iter().flat_map(|q| &q.choices);
        choices
            .map(|(sign, text)| format!("{sign}. {text}"))
            .filter(|c| !self.buttons.iter().any(|b| b.label == *c))
            .collect()
    }
}

/// Whatever settles a failed check settles the ask of its worker that stopped: left open, that
/// one would come up as a new card.
fn closes_stopped(send: &mut Send, stopped: &Ask) {
    send.after
        .get_or_insert_with(|| Call::new("ask.dismiss", json!({"id": stopped.id})));
}

/// The ask after `current` (`]`), wrapping to the first; the first when nothing is current.
#[must_use]
pub fn next(d: &Data, current: Option<&str>) -> Option<String> {
    let ids: Vec<&str> = d.asks().chain(d.notes()).map(|a| a.id.as_str()).collect();
    let at = current.and_then(|c| ids.iter().position(|i| *i == c));
    let i = at.map_or(0, |i| (i + 1) % ids.len().max(1));
    ids.get(i).map(|s| (*s).to_owned())
}

/// The call for what was typed into a card's input; `None` when there is nothing to send.
#[must_use]
pub fn submit(d: &Data, ask_id: &str, kind: TextKind, text: &str) -> Option<Send> {
    let mut send = typed(ask_id, kind, text)?;
    let stopped = d
        .asks()
        .find(|a| a.id == ask_id)
        .and_then(|a| d.stopped_after(a));
    if let Some(s) = stopped {
        closes_stopped(&mut send, s);
    }
    Some(send)
}

fn typed(ask_id: &str, kind: TextKind, text: &str) -> Option<Send> {
    let text = text.trim();
    match kind {
        TextKind::Deny => {
            let mut params = json!({"id": ask_id, "decision": "deny"});
            if !text.is_empty() {
                params["message"] = json!(text);
            }
            Some(send(t!("拒绝", "Deny"), "ask.decide", params))
        }
        TextKind::Answer if text.is_empty() => None,
        TextKind::Answer => Some(send(
            t!("回答", "Answer"),
            "ask.answer",
            json!({"id": ask_id, "text": text}),
        )),
    }
}

/// The nearest live leader on or above a node: where t!("转给负责人", "Pass to leader") sends a permission (#194).
#[must_use]
pub fn leader_for(d: &Data, n: &Node) -> Option<String> {
    let mut cur = Some(n);
    while let Some(node) = cur {
        if let Some(run) = node.leader_run_id.as_ref().and_then(|r| d.runs.get(r))
            && run.ended_at.is_none()
        {
            return Some(run.id.clone());
        }
        cur = node.parent_id.as_deref().and_then(|p| d.node(p));
    }
    None
}

fn path(d: &Data, n: &Node) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = n.parent_id.as_deref().and_then(|p| d.node(p));
    while let Some(p) = cur {
        out.push(p.title.clone());
        cur = p.parent_id.as_deref().and_then(|q| d.node(q));
    }
    out.reverse();
    out
}

/// What does not hold, and what the person can do about it.
fn lead(r: &verdict::Report, a: &Ask, stopped: bool) -> Vec<String> {
    let todo = match (r.unsure, accepts(a)) {
        // It says what to do itself.
        _ if r.unread => "",
        (true, true) => t!(
            "没有哪条没过，只是查不了。要不要就这样接受，由你定。",
            "Nothing failed; it just couldn't be checked. Accept it as is, or say what to change."
        ),
        (false, true) => t!(
            "可以就这样接受，也可以说要怎么改。",
            "Accept it as is, or say what to change."
        ),
        (_, false) => t!("说说要怎么改。", "Say what to change."),
    };
    let todo = if stopped {
        tf!(
            "worker 也停下来了，它的话在证据里。{todo}",
            "The worker stopped too; what it said is with the evidence. {todo}"
        )
    } else {
        todo.to_owned()
    };
    let todo = match &r.score {
        Some(s) if crate::ui::language::english() => format!("{s} {todo}"),
        Some(s) => format!("{s}{todo}"),
        None => todo,
    };
    [r.lead.clone(), todo]
        .into_iter()
        .filter(|l| !l.is_empty())
        .collect()
}

/// Whether the daemon takes [`verdict::ACCEPT`] for this ask (older ones did not offer it).
pub(super) fn accepts(a: &Ask) -> bool {
    // Accepting unread work would finish the task without it: only its own branch is delivered.
    a.options.iter().any(|o| o == verdict::ACCEPT) && !verdict::unread(&a.body)
}

fn body(a: &Ask, kind: Kind) -> Vec<String> {
    if kind == Kind::TerminalQuestion {
        let mut lines = questions(&a.body);
        lines.push(
            t!(
                "选项在它的终端里，点「去终端回答」去那里选。",
                "The options are in its terminal; click “Answer in terminal” to choose there."
            )
            .to_owned(),
        );
        return lines;
    }
    if kind == Kind::TerminalPermission {
        // Why and where go first: a clipped card cut exactly that off (Mac mini 12/17). What it
        // wants follows, see `quiet::shorten`.
        return vec![terminal_why(quiet::in_terminal(&a.body).1)];
    }
    if kind == Kind::Permission {
        return Vec::new();
    }
    if kind == Kind::PickVersion {
        return vec![
            t!(
                "看看几个版本，选一个。没选之前，这个任务不会接着跑。",
                "Look at the versions and pick one. The task does not go on until then."
            )
            .to_owned(),
        ];
    }
    vec![wording::person_text(a).unwrap_or_else(|| a.body.clone())]
}

/// The question texts in an `AskUserQuestion` body. The daemon caps long JSON, so each
/// `"question"` string is read on its own rather than parsing the whole document.
fn questions(body: &str) -> Vec<String> {
    let key = "\"question\"";
    body.match_indices(key)
        .filter_map(|(at, _)| {
            let rest = body[at + key.len()..].trim_start().strip_prefix(':')?;
            serde_json::Deserializer::from_str(rest.trim_start())
                .into_iter::<String>()
                .next()?
                .ok()
        })
        .filter(|q| !q.trim().is_empty())
        .collect()
}

/// The daemon's English line on why a permission went to the terminal, in Chinese. A line it
/// doesn't know stays as it came, with the hand-off said in Chinese.
fn terminal_why(line: &str) -> String {
    let why = line.trim_end_matches(ANSWER_IN_TERMINAL).trim();
    let now = captain_protocol::renamed(why);
    let why = match &*now {
        "Quoll stopped waiting for a decision." => t!(
            "等了太久没人处理，Quoll 不再替你等了。",
            "Nobody answered for too long; Quoll stopped waiting for you. "
        ),
        "Claude Code asks in its own dialog." => t!(
            "Claude Code 在它自己的对话框里问。",
            "Claude Code asks in its own dialog. "
        ),
        "" => "",
        other => other,
    };
    tf!(
        "{why}点「去终端回答」到它的终端里答。",
        "{why}Click “Answer in terminal” to answer there."
    )
}

#[cfg(test)]
#[path = "card_tests.rs"]
mod tests;
