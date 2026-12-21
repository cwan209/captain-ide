//! A leader that needs the person often says so only in its own terminal and waits (Mac mini
//! 12/17: 2 of 2 times), where someone watching Needs you never sees it. The guide asks for
//! `capi ask`; this is the mechanical net (#173): a leader turn that ends on a question, with no
//! open ask of its own for the person, files its last message as a question to the person. The
//! answer goes back to the leader like any answered ask.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard, PoisonError};

use captain_adapters::AgentEvent;
use captain_core::{AskKind, AskListParams, AskState, CreateAskParams, RunRole, TaskIntent};
use captain_protocol::CaptainError;
use regex::Regex;
use serde_json::Value;

use crate::bus::Subscription;
use crate::domain::{BoxFuture, Domain, Registry};
use crate::domains::text::clip;
use crate::events::Committed;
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

    fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn on_committed(&self, batch: &Committed) {
        for e in batch.0.iter() {
            let j = &e.json;
            let actor = j.get("actor").and_then(Value::as_str).unwrap_or_default();
            if j.get("type").and_then(Value::as_str) != Some("ask.routed") {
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
    }

    pub fn on_turn_ended(&self, run_id: &str, text: &str) -> Result<(), CaptainError> {
        let run = self.store.query(|c| c.run_get(run_id))?.run;
        let Some(task_id) = run.task_id.as_deref() else {
            return Ok(());
        };
        if run.role != RunRole::Leader || !asks_the_person(text) {
            return Ok(());
        }
        let author = format!("run:{}", run.id);
        let handed = self.lock().routed.get(&run.id).cloned().unwrap_or_default();
        let open = self.store.query(|c| {
            c.ask_list(&AskListParams {
                state: Some(AskState::Open),
                limit: Some(500),
                ..AskListParams::default()
            })
        })?;
        if open
            .items
            .iter()
            .any(|a| a.route_to == "user" && (a.author == author || handed.contains(&a.id)))
        {
            return Ok(());
        }
        let task = self.store.query(|c| c.task_get(task_id))?.task.task;
        // A tree already finished has nothing to wait on; its last words are not a question
        // (#177).
        if matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled) {
            return Ok(());
        }
        let p = CreateAskParams {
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
            .command_as(&author, |c, ctx| c.ask_create(ctx, &p))?;
        tracing::info!(
            run = run.id,
            ask = ask.ask.id,
            "leader question filed for the person"
        );
        Ok(())
    }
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
        for ch in line.chars() {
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

/// The last paragraph of a turn asks the person something: a question mark, or a request to
/// decide, in the leader's own words.
#[must_use]
pub fn asks_the_person(text: &str) -> bool {
    let trimmed = text.trim();
    let last = own_words(paragraphs(trimmed).last().copied().unwrap_or_default());
    let last = last.as_str();
    if last.contains('?') || last.contains('？') {
        return true;
    }
    let decision = DECISION.as_ref().is_some_and(|r| r.is_match(last));
    let negated = NEGATED.as_ref().is_some_and(|r| r.is_match(last)) || conditional_zai(last);
    decision && !negated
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
        let on_commit = self.rt.bus.on(move |b: &Committed| me.on_committed(b));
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
                if let Err(err) = me.on_turn_ended(&run_id, &text) {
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
mod tests {
    use super::*;

    #[test]
    fn questions_and_requests_but_not_reports() {
        assert!(asks_the_person("Done with step 1.\n\nShould I merge it?"));
        assert!(asks_the_person("需要你确认一下方案"));
        assert!(asks_the_person("Please approve the two drafts."));
        assert!(!asks_the_person(
            "Which one? I asked earlier.\n\nAll done now."
        ));
        assert!(!asks_the_person("新建并批准了两个子任务"));
        assert!(!asks_the_person("交给你决定的事已经转交"));
        assert!(!asks_the_person("不需要你处理"));
        assert!(!asks_the_person("在需要你决定时转交给你"));
        assert!(asks_the_person("现在需要你决定用哪个库"));
        assert!(!asks_the_person(
            "Nothing needs you; let me know if you want changes."
        ));
        assert!(!asks_the_person(
            "I will ask if you need to decide, let me know"
        ));
    }

    #[test]
    fn a_relayed_status_or_an_offer_to_go_on_asks_nothing() {
        // The lead passing on a worker's progress, ending on an offer (Mac mini 12/19).
        assert!(!asks_the_person(
            "worker 汇报：参数解析写完了，测试在跑。\n\n要我继续盯着吗？"
        ));
        assert!(!asks_the_person(
            "Tests pass on the worker's branch. Shall I continue?"
        ));
        assert!(!asks_the_person("Step 2 is done. Anything else?"));
        // The worker's own question, quoted: the lead answers those itself or routes them.
        assert!(!asks_the_person(
            "worker 说：「用 clap 还是手写解析？」我让它用 clap。"
        ));
        assert!(!asks_the_person(
            "Worker update:\n> Should I add a CHANGELOG?\nTold it yes."
        ));
        // A real question to the person still counts, next to an offer too.
        assert!(asks_the_person(
            "要加一个子任务补 CHANGELOG，还是去掉这条要求？"
        ));
        assert!(asks_the_person(
            "Should I merge it, or wait for review? Shall I continue?"
        ));
        assert!(asks_the_person("参数解析写完了。要不要也支持 --json？"));
    }
}
