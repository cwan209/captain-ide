//! `captain.mergeWhenDone` (1.88): the chat agent says for which task the person's "merge it when it is
//! done" was, in their words, before it promises anything. The daemon looks whether they said it and
//! whether something speaks against it (`pr_words/when_done.rs`), and keeps it. Whether it still
//! holds when the task is done is `pr_when_done.rs`.

use std::collections::HashMap;
use std::path::Path;

use captain_core::domains::captain::CaptainHistoryParams;
use captain_core::{Ask, CaptainMessage, Core, TaskIntent};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::Captain;
use super::pr::{spoken, squeezed};
use super::pr_when_done::{against, answered, root_of};
use crate::clock::iso_from_ms;
use crate::domains::captain::pr_words::{WANTS_FIRST, merges_and_solves, names_no_task, no_leave};
use crate::domains::verify::in_flight::InFlightFile;

/// How far back the words may stand: a promise is given when they are said.
const NEWEST: usize = 30;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MergeWhenDone {
    pub task_id: String,
    #[serde(default)]
    pub words: Option<String>,
    #[serde(default)]
    pub not_about: Option<String>,
    #[serde(default)]
    pub off: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Kept {
    pub words: String,
    /// The message or card that has them.
    pub source: String,
    /// When they said it, or when it was called off.
    pub at: String,
    pub off: bool,
    /// Later words of theirs that are about something else, as the chat agent read them.
    pub not_about: Vec<String>,
}

/// What was promised, by top task.
#[derive(Debug)]
pub(super) struct Promises(InFlightFile<Kept>);

impl Promises {
    pub(super) fn new(home: &Path) -> Self {
        let file = InFlightFile::named(home, "captain-merge-when-done.json");
        file.load();
        Self(file)
    }

    pub(super) fn all(&self) -> HashMap<String, Kept> {
        self.0.all()
    }

    fn keep(&self, root: &str, kept: Kept) {
        self.0.update(|m| {
            m.insert(root.to_owned(), kept);
        });
    }
}

fn no(why: &str) -> CaptainError {
    CaptainError::new(ErrorCode::Forbidden, why.to_owned())
}

/// `text` with its lines, each squeezed: a quote is known by its line.
fn squeezed_lines(text: &str) -> String {
    let lines = text.lines().map(squeezed);
    lines.collect::<Vec<_>>().join("\n")
}

/// Where the person said `words`: a message, or their answer to a card. The newest counts.
fn said(
    items: &[CaptainMessage],
    cards: &[Ask],
    words: &str,
    aside: &str,
) -> Result<Kept, CaptainError> {
    let aside = squeezed(aside);
    let words = squeezed(words);
    let kept = |source: &str, at: &str| Kept {
        words: words.clone(),
        source: source.to_owned(),
        at: at.to_owned(),
        off: false,
        not_about: Vec::new(),
    };
    let has = |text: &str| !words.is_empty() && squeezed(text).contains(&words);
    let mine = items.iter().rev().filter(|m| spoken(m, items)).take(NEWEST);
    let typed = mine
        .filter(|m| !m.body.starts_with("Answer to your question "))
        .find(|m| has(&m.body))
        .map(|m| (kept(&m.id, &m.created_at), m.body.as_str()));
    let clicked = cards.iter().filter_map(|a| {
        let (answer, at) = (a.answer.as_deref()?, a.answered_at.as_deref()?);
        let theirs = a.closed_by.as_deref() == Some("user") && has(answer);
        theirs.then(|| (kept(&a.id, at), answer))
    });
    let Some((found, whole)) = typed
        .into_iter()
        .chain(clicked)
        .max_by(|a, b| a.0.at.cmp(&b.0.at))
    else {
        return Err(no(
            "Not kept: the person did not say this lately. Copy their own words",
        ));
    };
    let whole = squeezed_lines(whole);
    if !aside.is_empty() {
        if !whole.contains(&aside) || aside.contains(&words) || words.contains(&aside) {
            return Err(no(
                "Not kept: what --not-about has must be another part of the same message, copied",
            ));
        }
        if names_no_task(&aside) {
            return Err(no(
                "Not kept: the part in --not-about names no other task, so it is about this one too. Do not promise it: a card asks them when it is done",
            ));
        }
    }
    match no_leave(&whole, &words, &aside) {
        None => Ok(found),
        Some(why) if aside.is_empty() && why == WANTS_FIRST => Err(no(&format!(
            "Not kept: {why}. Only when that part is plainly about another task, run this again and add --not-about '<that part, copied>'. Otherwise do not promise it: tell them in a few words that a card asks them when it is done"
        ))),
        // "都合了吧，有冲突就解掉" was refused here, and a card asked for it again (real Claude, 12/26).
        Some(_) if merges_and_solves(&words) => Err(no(
            "Not kept, and not needed: this is an order to merge now, conflicts solved on the way. It holds until that is done, so promise nothing and ask nothing. Have the conflict solved, then run `capi captain pr merge <url>` with the same --words",
        )),
        Some(why) => Err(no(&format!(
            "Not kept: {why}. Do not promise it: tell them in a few words that a card asks them when it is done"
        ))),
    }
}

impl Captain {
    pub fn merge_when_done(
        &self,
        caller: Option<&str>,
        p: &MergeWhenDone,
    ) -> Result<Value, CaptainError> {
        self.itself(caller, "only Quoll keeps this")?;
        let promised = self.merge_promises.all();
        let (root, kept, said) = self.store.query(|c| self.kept(c, p, &promised))?;
        let on = !kept.off;
        self.merge_promises.keep(&root, kept);
        // Its news came before the words did.
        let now = if on {
            self.to_merge(&root)?
        } else {
            String::new()
        };
        Ok(json!({ "taskId": root, "on": on, "said": format!("{said}{now}") }))
    }

    fn kept(
        &self,
        c: &Core,
        p: &MergeWhenDone,
        promised: &HashMap<String, Kept>,
    ) -> Result<(String, Kept, &'static str), CaptainError> {
        let task = c.task_get(&p.task_id)?.task.task;
        let all = c.task_nodes()?;
        let nodes = all.values().map(|n| (n.task.id.as_str(), n)).collect();
        let root = root_of(&nodes, &task.id).unwrap_or(&task);
        if root.intent == TaskIntent::Cancelled || root.archived_at.is_some() {
            return Err(no("Not kept: this task is cancelled or archived"));
        }
        let before = promised.get(&root.id);
        if p.off {
            let kept = Kept {
                words: String::new(),
                source: String::new(),
                at: iso_from_ms(self.rt.clock.now_ms()),
                off: true,
                not_about: Vec::new(),
            };
            return Ok((
                root.id.clone(),
                kept,
                "Off: a card asks them when it is done.",
            ));
        }
        let page = c.captain_history(&CaptainHistoryParams {
            limit: Some(super::pr_list::LOOK_BACK),
            cursor: None,
        })?;
        if let Some(other) = p.not_about.as_ref().filter(|_| p.words.is_none()) {
            let Some(before) = before.filter(|k| !k.off) else {
                return Err(no("nothing was kept for this task: use --words first"));
            };
            let theirs = |m: &&CaptainMessage| {
                spoken(m, &page.items) && squeezed(&m.body).contains(&squeezed(other))
            };
            let Some(m) = page.items.iter().rev().find(theirs) else {
                return Err(no("the person did not say this. Copy their own words"));
            };
            if names_no_task(&m.body) {
                return Err(no(
                    "these words name no task, so they are about this one too. Ask them on a card",
                ));
            }
            let mut kept = before.clone();
            kept.not_about.push(squeezed(&m.body));
            return Ok((
                root.id.clone(),
                kept,
                "Kept: those words are about something else.",
            ));
        }
        let cards = answered(c)?;
        let kept = said(
            &page.items,
            &cards,
            p.words.as_deref().unwrap_or_default(),
            p.not_about.as_deref().unwrap_or_default(),
        )?;
        if before.is_some_and(|k| k.off && k.at > kept.at) {
            return Err(no(
                "Not kept: it was called off after they said this. They have to say it again",
            ));
        }
        if let Some(later) = against(c, root, &kept, "", &page.items, &cards)?.first() {
            return Err(no(&format!(
                "Not kept: they wrote since: {later}. A card asks them when it is done"
            )));
        }
        Ok((
            root.id.clone(),
            kept,
            "Kept, for this task only: you may tell the person that it is merged by itself once it is checked, its checks are green and nothing conflicts. When they want it held, in whatever words, run this with --off.",
        ))
    }
}

#[cfg(test)]
mod tests {
    use captain_core::{CaptainMessageKind, Origin};

    use super::*;

    fn at(min: i64) -> String {
        iso_from_ms(1_800_000_000_000 + min * 60_000)
    }

    fn typed(min: i64, body: &str) -> CaptainMessage {
        CaptainMessage {
            id: format!("m_{min}"),
            run_id: "r_1".into(),
            turn_id: format!("t_{min}"),
            origin: Origin::User,
            kind: CaptainMessageKind::UserText,
            body: body.into(),
            ok: None,
            created_at: at(min),
        }
    }

    #[test]
    fn only_what_the_person_said_is_kept() {
        let wish = "加个搜索框，做完不用问我，直接合并";
        let mut items = vec![typed(1, wish), typed(2, "再加个登录页")];
        let found = |items: &[CaptainMessage], words: &str| said(items, &[], words, "");
        let kept = found(&items, "做完不用问我，直接合并").unwrap();
        assert_eq!((kept.source.as_str(), kept.off), ("m_1", false));
        assert!(found(&items, "登录页做完直接合并").is_err(), "made up");
        assert!(found(&items, "再加个登录页").is_err(), "says no such thing");
        let refused = |words: &str| said(&[typed(1, words)], &[], words, "").unwrap_err();
        let no = refused("都合了吧，有冲突就解掉").body.message;
        assert!(no.contains("order to merge now"), "{no}");
        for words in [
            "有冲突就解掉",
            "先别合，有冲突就解掉",
            "明天合了吧，有冲突就解掉",
        ] {
            let no = refused(words).body.message;
            assert!(no.contains("a card asks them"), "{words}: {no}");
        }
        // Two tasks in one message: what is about the other one is copied too, and names it.
        let two = "money 那个做完直接合，names 那个做完我要自己看一眼";
        let both = [typed(1, two)];
        let kept = |aside: &str| said(&both, &[], "money 那个做完直接合", aside);
        let no = kept("").unwrap_err().body.message;
        assert!(no.contains("--not-about"), "{no}");
        assert!(kept("names 那个做完我要自己看一眼").is_ok());
        assert!(kept("我要自己看一眼").is_err(), "names no task");
        assert!(kept("names 那个先放着").is_err(), "made up");
        assert!(kept(two).is_err(), "all of it");
        // The agent leaves the condition out of what it copies.
        items.push(typed(3, "登录页做完直接合并，除非动到数据库"));
        let no = found(&items, "登录页做完直接合并").unwrap_err();
        assert!(
            no.body.message.contains("the message"),
            "{}",
            no.body.message
        );
        // Quoll's own words in a message about an answer are not the person's.
        items.push(typed(
            4,
            "Answer to your question a_1:\n> 做完直接合并 #9 吗？\n不",
        ));
        assert!(found(&items, "做完直接合并 #9").is_err());
    }
}
