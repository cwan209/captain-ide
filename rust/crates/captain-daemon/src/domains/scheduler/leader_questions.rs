//! A leader that needs the person often says so only in its own terminal and waits (Mac mini
//! 12/17: 2 of 2 times), where someone watching Needs you never sees it. The guide asks for
//! `capi ask`; this is the mechanical net (#173): a leader turn that ends on a question, with no
//! open ask of its own for the person, files its last message as a question to the person. The
//! answer goes back to the leader like any answered ask.
//!
//! The leader is told first to ask properly: one card per question, with answers to click, and only
//! what it cannot settle itself (Luke 12/22: two questions stood only in the terminal, repeated turn
//! after turn, beside a plan he could approve without seeing them). Its words are filed as they are
//! only when its next turn leaves them unasked. That holds for a leader whose tree is at work too:
//! no pattern tells a question from a closing report for sure, and reports became red cards that
//! went away by themselves (real Claude, 12/23). The leader knows which it was.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex};

use captain_adapters::{AgentEvent, Origin, QUESTIONS_NOT_ASKED};
use captain_core::{
    Ask, AskKind, AskListParams, AskState, CreateAskParams, Run, RunRole, TaskIntent,
};
use captain_protocol::CaptainError;
use regex::Regex;
use serde_json::Value;

use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::plans::planner;
use crate::domains::text::clip;
use crate::events::Committed;
use crate::own_lock::{self, OwnGuard};
use crate::run_control::{AgentEventMsg, short_id};
use crate::runtime::Runtime;
use crate::store::Store;

#[derive(Debug, Default)]
struct State {
    /// Asks each leader handed to the person (`capi ask route … --route-to user`). Such an ask
    /// already puts the matter in Needs you; filing the turn's closing question too showed the
    /// same thing twice, and the copy stayed open after the person answered the first (Mac mini
    /// 12/17).
    routed: HashMap<String, HashSet<String>>,
    /// What a leader asked in its terminal, by run, while it is told to ask on cards.
    told: HashMap<String, String>,
    subs: Vec<Subscription>,
}

#[derive(Debug)]
pub struct LeaderQuestions {
    rt: Arc<Runtime>,
    store: Arc<Store>,
    state: Mutex<State>,
}

impl LeaderQuestions {
    #[must_use]
    pub fn new(rt: Arc<Runtime>, store: Arc<Store>) -> Arc<Self> {
        Arc::new(Self {
            rt,
            store,
            state: Mutex::new(State::default()),
        })
    }

    fn lock(&self) -> OwnGuard<'_, State> {
        own_lock::lock(&self.state)
    }

    /// Bus listener, under the store lock: returns the asks the person closed without an answer.
    fn on_committed(&self, batch: &Committed) -> Vec<String> {
        let mut closed = Vec::new();
        for e in batch.0.iter() {
            let j = &e.json;
            let actor = j.get("actor").and_then(Value::as_str).unwrap_or_default();
            let kind = j.get("type").and_then(Value::as_str);
            if kind == Some("ask.dismissed") && actor == "user" {
                closed.push(e.entity_id.clone());
            }
            if kind == Some("ask.created")
                && let Some(ask) = j.pointer("/payload/ask")
                && ask.get("routeTo").and_then(Value::as_str) == Some("user")
                && let Some(run) = ask.get("author").and_then(Value::as_str)
                && let Some(run) = run.strip_prefix("run:")
            {
                // It asked on a card, as told. Answered before the turn ended, that card was not
                // open any more, and the same question was filed again (exploratory test 12/23).
                self.lock().told.remove(run);
            }
            if kind != Some("ask.routed") {
                continue;
            }
            let Some(run_id) = actor.strip_prefix("run:") else {
                continue;
            };
            let to = j
                .get("payload")
                .and_then(|p| p.get("after"))
                .and_then(|a| a.get("routeTo"))
                .and_then(Value::as_str);
            if to != Some("user") {
                continue;
            }
            self.lock()
                .routed
                .entry(run_id.to_owned())
                .or_default()
                .insert(e.entity_id.clone());
        }
        closed
    }

    /// A question the person closed unanswered: without a word its agent keeps waiting for it. A
    /// leader asked again; a worker waited for good, and an eval with it never ended (12/23).
    async fn on_closed(&self, ask_id: &str) -> Result<(), CaptainError> {
        let ask = self.store.query(|c| c.ask_get(ask_id))?.ask;
        let Some(run_id) = ask.author.strip_prefix("run:") else {
            return Ok(());
        };
        // One it goes on without has its answer: what it recommended.
        if ask.kind != AskKind::Question || ask.goes_on_with.is_some() {
            return Ok(());
        }
        // Asked before a daemon restart, the question's leader goes on as a new run.
        let Some(run) = self.store.query(|c| c.run_carrying_on(run_id))? else {
            return Ok(());
        };
        let say_where = match run.role {
            RunRole::Leader => "in the plan or the task",
            RunRole::Worker => "in your last message",
            _ => return Ok(()),
        };
        let text = format!(
            "[Quoll] The person closed your question {} without an answer:\n{}\nSettle it yourself with the choice you think best, say {say_where} what you chose, and do not ask it again.",
            short_id(&ask.id),
            clip(ask.body.trim(), 400)
        );
        self.rt
            .run_control()
            .send_to_run(&run.id, &text, Origin::System)
            .await
            .map(|_| ())
    }

    /// The run's own asks it waits for the person to answer, those from before a daemon restart too: the
    /// leader goes on as a new run, and was told that it had not asked (exploratory test 12/23).
    fn open_with_person(&self, run: &Run) -> Result<Vec<Ask>, CaptainError> {
        let author = format!("run:{}", run.id);
        let handed = self.lock().routed.get(&run.id).cloned().unwrap_or_default();
        self.store.query(|c| {
            let mut open = c.ask_all(&AskListParams {
                state: Some(AskState::Open),
                ..AskListParams::default()
            })?;
            open.retain(|a| a.route_to == "user" && a.goes_on_with.is_none());
            let mut own = Vec::new();
            for a in open {
                let before = a.author.strip_prefix("run:").filter(|_| a.author != author);
                let goes_on = match before {
                    Some(id) => c.run_carrying_on(id)?.is_some_and(|r| r.id == run.id),
                    None => a.author == author,
                };
                if goes_on || handed.contains(&a.id) {
                    own.push(a);
                }
            }
            Ok(own)
        })
    }

    pub async fn on_turn_ended(&self, run_id: &str, text: &str) -> Result<(), CaptainError> {
        let run = self.store.query(|c| c.run_get(run_id))?.run;
        let Some(task_id) = run.task_id.as_deref() else {
            return Ok(());
        };
        if run.role != RunRole::Leader {
            return Ok(());
        }
        let told = self.lock().told.remove(&run.id);
        let (reviews, others): (Vec<Ask>, Vec<Ask>) = self
            .open_with_person(&run)?
            .into_iter()
            .partition(|a| a.kind == AskKind::PlanReview);
        if !others.is_empty() {
            return Ok(());
        }
        // The plan it submitted is a card already, and says nothing about its other questions.
        let asks = if reviews.is_empty() {
            asks_the_person(text)
        } else {
            asks_beyond_approval(text)
        };
        if let Some(before) = told {
            if settled(text) {
                return Ok(());
            }
            return self.file(&run, task_id, if asks { text } else { &before });
        }
        if !asks {
            return Ok(());
        }
        let planning =
            self.store.query(|c| planner(c, task_id))?.as_deref() == Some(run.id.as_str());
        let say = if planning {
            ask_on_cards(task_id)
        } else {
            ask_or_settle(task_id)
        };
        self.lock().told.insert(run.id.clone(), text.to_owned());
        let sent = self
            .rt
            .run_control()
            .send_to_run(&run.id, &say, Origin::System)
            .await;
        if let Err(err) = sent {
            tracing::warn!(run = run.id, error = %err, "could not tell a leader to ask on cards");
            self.lock().told.remove(&run.id);
            return self.file(&run, task_id, text);
        }
        Ok(())
    }

    /// Files what the leader said as a question to the person.
    fn file(&self, run: &Run, task_id: &str, text: &str) -> Result<(), CaptainError> {
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        // A tree already finished has nothing to wait on; its last words are not a question
        // (#177).
        if matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled) {
            return Ok(());
        }
        let p = CreateAskParams {
            goes_on_with: None,
            reason: None,
            options: Vec::new(),
            body: format!(
                "The leader of \"{}\" ({}) is waiting on you:\n{}",
                task.title,
                short_id(&task.id),
                clip(text.trim(), 1500)
            ),
            task_id: Some(task.id.clone()),
            run_id: Some(run.id.clone()),
            kind: Some(AskKind::Question),
            route_to: Some("user".into()),
            request_id: None,
        };
        let ask = self
            .store
            .command_as(&format!("run:{}", run.id), |c, ctx| c.ask_create(ctx, &p))?;
        tracing::info!(
            run = run.id,
            ask = ask.ask.id,
            "leader question filed for the person"
        );
        Ok(())
    }
}

/// What a leader answers when it needs nothing from the person after all.
const SETTLED: &str = "settled";

fn settled(text: &str) -> bool {
    text.lines().any(|l| {
        l.trim_matches(|c: char| !c.is_alphanumeric())
            .eq_ignore_ascii_case(SETTLED)
    })
}

fn ask_on_cards(task_id: &str) -> String {
    let id = short_id(task_id);
    format!(
        "{QUESTIONS_NOT_ASKED} Your turn ended on a question to the person, but only in this terminal: they do not read it, and could approve the plan without seeing the question. Go through your questions. Settle yourself every one you can: choose, and write the choice and why in the plan's prose. For each one that changes the plan and only the person can answer, run `capi ask create \"<question>\" --task-id {id} --route-to user --options \"<answer 1>\" --options \"<answer 2>\"`: one question per command, in words that make sense without this terminal, with two to four short answers. Then end your turn without repeating them. If none is left, reply \"{SETTLED}\" on a line of its own."
    )
}

/// The same for a leader whose tree is at work: often it only reported.
fn ask_or_settle(task_id: &str) -> String {
    let id = short_id(task_id);
    format!(
        "{QUESTIONS_NOT_ASKED} Your turn ended on what reads like a question or a request to the person, but only in this terminal, which they do not read. If it was only a report, or an offer they need not answer, nothing is missing: your report is kept as the result of the task. A card closes when the task finishes, so what the person may look at later belongs in the report, not on a card. Settle yourself what you can: choose, and log the choice and why on the task (`capi task log {id} --kind note --text \"…\"`). For each thing that this task still needs and only the person can answer, run `capi ask create \"<question>\" --task-id {id} --route-to user --options \"<answer 1>\" --options \"<answer 2>\"`: one question per command, in words that make sense without this terminal, with two to four short answers, and end your turn without repeating them. If none is left for the person, reply \"{SETTLED}\" on a line of its own and nothing else."
    )
}

// A request to the person, not a word that also turns up in status reports: bare 批准
// ("新建并批准了"), 你决定 ("交给你决定") and 等你 filed two progress reports as questions on the Mac
// mini (12/17).
static DECISION: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)需要你(确认|决定|批准|回复|选|看)|请你|请确认|你确认一下|你来(决定|定)|由你(决定|定)|等你(确认|决定|批准|回复|的回复)|要不要|是否同意|请批准|please (confirm|approve|decide|let me know)|let me know|your (call|decision|approval)|should i(?-u:\b)|do you want|which (one|option)",
    )
    .ok()
});

/// Announces a request instead of making it: "到时我会发卡片请你在打印预览里看一眼" at the end of a progress
/// report became a red card with no question on it (real Claude, 12/23).
static ANNOUNCED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    // Not a bare 会 or 将: 会议, and 将 in the sense of 把.
    Regex::new(
        r"((我会|会发|会再|会把)[^。！!，,；;\n]{0,20}(请你|需要你|等你)|(会|将|再)请你)[^。！!，,；;\n]*",
    )
    .ok()
});

/// Said only to rule something out ("nothing needs you", "不需要你处理") or as a condition for
/// later ("在需要你决定时转交给你", Mac mini 12/17): neither asks anything now. The TS pattern's
/// `(?<![现正还实存])在` has no lookbehind here: [`conditional_zai`] checks it.
static NEGATED: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(不|无|没有|无需|不用)(需要你|等你|请你)|(如果|若|当|一旦)[^。！!\n]{0,20}(需要你|等你)|(需要你|等你)[^。！!\n]{0,8}(时|的话)|nothing needs you|no (action|decision) needed|(?-u:\b)if (you|your) ",
    )
    .ok()
});

static AFTER_ZAI: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"^[^。！!\n]{0,20}(需要你|等你)").ok());

/// `在 … 需要你/等你` as a condition, unless 在 is part of 现在, 正在, 还在, 实在 or 存在.
fn conditional_zai(text: &str) -> bool {
    let Some(after) = AFTER_ZAI.as_ref() else {
        return false;
    };
    let mut prev: Option<char> = None;
    for (i, ch) in text.char_indices() {
        if ch == '在'
            && !matches!(prev, Some('现' | '正' | '还' | '实' | '存'))
            && text
                .get(i + ch.len_utf8()..)
                .is_some_and(|rest| after.is_match(rest))
        {
            return true;
        }
        prev = Some(ch);
    }
    false
}

/// An offer to go on ("要我继续吗？", "Shall I continue?"): a leader's subtasks run without it, so
/// it decides nothing. A lead relaying a worker's progress ended on one, and the person got a
/// Needs-you item that was only a status update (Mac mini 12/19).
static OFFER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?i)(要|需要|让)我(继续|接着|往下)|继续(吗|么|嘛)|还有(什么|别的|其他)|有(什么|其他|别的)(要|需要)|(shall|should|can) i (continue|proceed|go on|keep going)|want me to (continue|proceed|go on|keep going)|anything else",
    )
    .ok()
});

/// What the leader says in its own voice: quoted words (a worker's message it relays, `> …`
/// lines, 「…」 or “…”) ask the person nothing, and neither do offers to go on.
fn own_words(text: &str) -> String {
    let mut out = String::new();
    let mut depth = 0usize;
    for line in text.lines() {
        if line.trim_start().starts_with('>') {
            continue;
        }
        // Code asks nothing either: a ternary, `a?.b`, a pattern.
        let paired = line.matches('`').count() % 2 == 0;
        let mut code = false;
        for ch in line.chars() {
            if ch == '`' && paired {
                code = !code;
            }
            if code {
                continue;
            }
            match ch {
                '「' | '“' | '『' => depth += 1,
                '」' | '”' | '』' => depth = depth.saturating_sub(1),
                _ if depth == 0 => out.push(ch),
                _ => {}
            }
        }
        out.push('\n');
    }
    let offer = |s: &str| OFFER.as_ref().is_some_and(|r| r.is_match(s));
    sentences(&out).filter(|s| !offer(s)).collect()
}

/// Sentences with their closing mark.
fn sentences(text: &str) -> impl Iterator<Item = &str> {
    let mut start = 0;
    let mut cuts = Vec::new();
    for (i, ch) in text.char_indices() {
        if matches!(ch, '。' | '！' | '!' | '？' | '?' | '\n' | '.') {
            cuts.push((start, i + ch.len_utf8()));
            start = i + ch.len_utf8();
        }
    }
    cuts.push((start, text.len()));
    cuts.into_iter().filter_map(move |(a, b)| text.get(a..b))
}

/// Not the one of an address: "`GET /bookings?status=cancelled` 会列出…, 目前没有需要你处理的事" became a
/// red card (real Claude, 12/23). "选哪个?A 还是 B" is a question: no address has Chinese there.
fn question_mark(text: &str) -> bool {
    let mut chars = text.chars().peekable();
    let mut before = ' ';
    while let Some(ch) = chars.next() {
        let inside = before.is_ascii() && chars.peek().is_some_and(char::is_ascii_alphanumeric);
        if ch == '？' || (ch == '?' && !inside) {
            return true;
        }
        before = ch;
    }
    false
}

/// The last paragraph of a turn asks the person something: a question mark, or a request to
/// decide, in the leader's own words.
#[must_use]
pub fn asks_the_person(text: &str) -> bool {
    let trimmed = text.trim();
    let last = own_words(paragraphs(trimmed).last().copied().unwrap_or_default());
    let last = last.as_str();
    if question_mark(last) {
        return true;
    }
    let now = ANNOUNCED
        .as_ref()
        .map_or(last.into(), |r| r.replace_all(last, ""));
    let decision = DECISION.as_ref().is_some_and(|r| r.is_match(&now));
    let negated = NEGATED.as_ref().is_some_and(|r| r.is_match(last)) || conditional_zai(last);
    decision && !negated
}

/// Words about approving the plan, which its own review card asks already.
static APPROVAL: LazyLock<Option<Regex>> =
    LazyLock::new(|| Regex::new(r"(?i)approv|批准|审批|审阅").ok());

/// [`asks_the_person`] while the leader's plan waits for review: a question of its own, not the
/// approval again.
#[must_use]
pub fn asks_beyond_approval(text: &str) -> bool {
    let trimmed = text.trim();
    let last = paragraphs(trimmed).last().copied().unwrap_or_default();
    let rest: String = sentences(last)
        .filter(|s| !APPROVAL.as_ref().is_some_and(|r| r.is_match(s)))
        .collect();
    asks_the_person(&rest)
}

/// `text.split(/\n\s*\n/)`.
fn paragraphs(text: &str) -> Vec<&str> {
    static SPLIT: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"\n\s*\n").ok());
    SPLIT
        .as_ref()
        .map_or_else(|| vec![text], |r| r.split(text).collect())
}

impl Domain for LeaderQuestions {
    fn name(&self) -> &'static str {
        "leader-questions"
    }

    fn register(self: Arc<Self>, _reg: &mut Registry) -> Result<(), CaptainError> {
        Ok(())
    }

    fn start(self: Arc<Self>) -> BoxFuture<'static, Result<(), CaptainError>> {
        let me = Arc::clone(&self);
        let on_commit = self.rt.bus.on(move |b: &Committed| {
            for id in me.on_committed(b) {
                let me = Arc::clone(&me);
                tokio::spawn(async move {
                    if let Err(err) = me.on_closed(&id).await {
                        tracing::warn!(ask = id, error = %err, "could not tell a leader its question was closed");
                    }
                });
            }
        });
        let me = Arc::clone(&self);
        let on_event = self.rt.bus.on(move |m: &AgentEventMsg| {
            let AgentEvent::TurnEnded {
                last_message: Some(text),
                ..
            } = &m.event
            else {
                return;
            };
            let me = Arc::clone(&me);
            let (run_id, text) = (m.run_id.clone(), text.clone());
            tokio::spawn(async move {
                if let Err(err) = me.on_turn_ended(&run_id, &text).await {
                    tracing::warn!(run = run_id, error = %err, "could not check a leader turn for a question");
                }
            });
        });
        self.lock().subs.extend([on_commit, on_event]);
        Box::pin(async { Ok(()) })
    }

    fn stop(self: Arc<Self>) -> BoxFuture<'static, ()> {
        self.lock().subs.clear();
        Box::pin(async {})
    }
}

#[cfg(test)]
#[path = "leader_questions_tests.rs"]
mod tests;
