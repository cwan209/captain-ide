//! "#2 绿了就合", from the person's word until the checks have passed. The daemon keeps it: as one of the
//! person's newest messages it was gone after five more, or after any word about something else
//! (real Claude, 12/26). Whether what they wrote since is against it is `pr_words/since_green.rs`.

use std::path::Path;

use captain_core::domains::captain::CaptainHistoryParams;
use captain_core::{Ask, CaptainMessage, Core};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use super::Captain;
use super::pr::{Given, PrOrder, card_hint, row_of, spoken, squeezed};
use super::pr_list::LOOK_BACK;
use super::pr_when_done::answered;
use crate::clock::ms_from_iso;
use crate::domains::captain::pr_words::{Action, holds_up, is_named, is_of_others, undoes_green};
use crate::domains::text::clip;
use crate::domains::verify::in_flight::InFlightFile;

/// Checks that take longer than this come back to another day's work.
const HOLDS_MS: i64 = 24 * 3_600_000;

/// What they said, and when.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Kept {
    words: String,
    source: String,
    at_ms: i64,
    pub(super) solves: bool,
    /// It did not wait for the checks: a conflict was in the way (`pr_solved.rs`).
    #[serde(default)]
    at_once: bool,
}

impl Kept {
    /// What the person wrote in `m`, when it is no older than an order kept may be.
    pub(super) fn of(m: &CaptainMessage, now_ms: i64) -> Option<Self> {
        let at_ms = ms_from_iso(&m.created_at).filter(|t| now_ms - t < HOLDS_MS)?;
        Some(Self {
            words: squeezed(&m.body),
            source: m.id.clone(),
            at_ms,
            solves: true,
            at_once: true,
        })
    }
}

/// By the address of the PR.
#[derive(Debug)]
pub(super) struct Green(InFlightFile<Kept>);

impl Green {
    pub(super) fn new(home: &Path) -> Self {
        let file = InFlightFile::named(home, "captain-merge-when-green.json");
        file.load();
        Self(file)
    }

    /// Whether it is a new one.
    pub(super) fn keep(&self, url: &str, given: &Given, words: &str) -> bool {
        let new = self.0.get(url).is_none_or(|k| k.source != given.source);
        self.0.update(|m| {
            m.retain(|_, k| given.at - k.at_ms < HOLDS_MS);
            let kept = Kept {
                words: squeezed(words),
                source: given.source.clone(),
                at_ms: given.at,
                solves: given.solves,
                at_once: given.condition.is_none(),
            };
            m.insert(url.to_owned(), kept);
        });
        new
    }

    pub(super) fn kept(&self, url: &str, now_ms: i64) -> Option<Kept> {
        self.0.get(url).filter(|k| now_ms - k.at_ms < HOLDS_MS)
    }

    /// Where the person gave the order kept for the PR `key` (`owner/repo#7`).
    pub(super) fn source_of(&self, key: &str) -> Option<String> {
        self.0.get(&address_of(key)?).map(|k| k.source)
    }

    /// Whether an order for the PR `key` waits.
    pub(super) fn keeps(&self, key: &str, now_ms: i64) -> bool {
        address_of(key).is_some_and(|url| self.kept(&url, now_ms).is_some())
    }

    pub(super) fn over(&self, url: &str) {
        if self.0.get(url).is_some() {
            self.0.update(|m| {
                m.remove(url);
            });
        }
    }
}

fn address_of(key: &str) -> Option<String> {
    let (repo, number) = key.rsplit_once('#')?;
    Some(format!("https://github.com/{repo}/pull/{number}"))
}

/// What the person wrote since that takes the order for the PR at `url` back, or may do so.
fn against(kept: &Kept, url: &str, items: &[CaptainMessage], cards: &[Ask]) -> Option<String> {
    let since = |at: &str| ms_from_iso(at).is_none_or(|t| t > kept.at_ms);
    let mut next = true;
    let typed = items
        .iter()
        .filter(|m| spoken(m, items) && m.id != kept.source && since(&m.created_at))
        .filter(|m| !cards.iter().any(|a| m.body.starts_with(&row_of(&a.id))));
    for m in typed {
        if undoes_green(&m.body, url, next) {
            return Some(m.body.clone());
        }
        next = false;
    }
    let mut later = cards
        .iter()
        .filter(|a| a.id != kept.source && a.answered_at.as_deref().is_some_and(since));
    later.find_map(|a| {
        let answer = a.answer.as_deref()?;
        let undone = if is_named(&a.body, url) {
            undoes_green(answer, url, false) || holds_up(answer)
        } else {
            !is_of_others(&a.body, url) && holds_up(answer)
        };
        undone.then(|| answer.to_owned())
    })
}

/// What the person wrote after `kept`: their messages, and their answers to cards.
pub(super) fn said_after<'a>(
    kept: &Kept,
    items: &'a [CaptainMessage],
    cards: &'a [Ask],
) -> Vec<&'a str> {
    let later = |at: &str| ms_from_iso(at).is_none_or(|t| t > kept.at_ms);
    let typed = (items.iter())
        .filter(|m| spoken(m, items) && m.id != kept.source && later(&m.created_at))
        .filter(|m| !cards.iter().any(|a| m.body.starts_with(&row_of(&a.id))))
        .map(|m| m.body.as_str());
    let answers = (cards.iter())
        .filter(|a| a.id != kept.source && a.answered_at.as_deref().is_some_and(later))
        .filter_map(|a| a.answer.as_deref());
    typed.chain(answers).collect()
}

/// Whether the message that has the words can still be read and was not taken back, and everything
/// said since is there to look at.
fn stands(kept: &Kept, items: &[CaptainMessage], cards: &[Ask]) -> bool {
    items
        .iter()
        .any(|m| m.id == kept.source && spoken(m, items))
        || cards.iter().any(|a| a.id == kept.source)
            && items
                .first()
                .and_then(|m| ms_from_iso(&m.created_at))
                .is_some_and(|t| t <= kept.at_ms)
}

/// The chat since `kept` and the cards answered.
pub(super) fn since(c: &Core) -> Result<(Vec<CaptainMessage>, Vec<Ask>), CaptainError> {
    let page = c.captain_history(&CaptainHistoryParams {
        limit: Some(LOOK_BACK),
        cursor: None,
    })?;
    Ok((page.items, answered(c)?))
}

/// Whether `kept` still stands, and nothing they wrote since is against it.
pub(super) fn unopposed(c: &Core, kept: &Kept, url: &str) -> Result<bool, CaptainError> {
    let (items, cards) = since(c)?;
    Ok(stands(kept, &items, &cards) && against(kept, url, &items, &cards).is_none())
}

impl Captain {
    /// The order kept for the PR of `p`, when `p` rests on its words. An error when they took it back.
    pub(super) fn kept_green(&self, p: &PrOrder) -> Result<Option<Given>, CaptainError> {
        let words = squeezed(&p.words);
        let fits = |k: &Kept| !words.is_empty() && k.words.contains(words.as_str());
        let kept = self.merge_green.kept(&p.url, self.rt.clock.now_ms());
        let Some(kept) = kept.filter(|k| p.action == Action::Merge && fits(k)) else {
            return Ok(None);
        };
        let (items, cards) = self.store.query(since)?;
        if !stands(&kept, &items, &cards) {
            return Ok(None);
        }
        if let Some(later) = against(&kept, &p.url, &items, &cards) {
            let why = format!(
                "Not done: they wrote since: \"{}\".",
                clip(&squeezed(&later), 200)
            );
            return Err(CaptainError::new(ErrorCode::Forbidden, why).with_hint(card_hint(p)));
        }
        Ok(Some(Given {
            source: kept.source,
            at: kept.at_ms,
            solves: kept.solves,
            condition: (!kept.at_once).then_some(kept.words),
            wish: None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use captain_core::{CaptainMessageKind, Origin};
    use serde_json::json;

    use super::*;
    use crate::clock::iso_from_ms;

    const URL: &str = "https://github.com/acme/app/pull/2";
    const NOW: i64 = 1_800_000_000_000;

    fn typed(min: i64, body: &str) -> CaptainMessage {
        CaptainMessage {
            id: format!("m_{min}"),
            run_id: "r_1".into(),
            turn_id: "t".into(),
            origin: Origin::User,
            kind: CaptainMessageKind::UserText,
            body: body.into(),
            ok: None,
            created_at: iso_from_ms(NOW + min * 60_000),
        }
    }

    fn card(min: i64, body: &str, answer: &str) -> Ask {
        serde_json::from_value(json!({
            "id": "a_1", "author": "captain", "kind": "question", "body": body,
            "routeTo": "user", "state": "answered", "answer": answer, "closedBy": "user",
            "createdAt": iso_from_ms(NOW), "answeredAt": iso_from_ms(NOW + min * 60_000),
        }))
        .unwrap()
    }

    fn kept() -> Kept {
        Kept {
            words: "#2 绿了就合".into(),
            source: "m_0".into(),
            at_ms: NOW,
            solves: false,
            at_once: false,
        }
    }

    #[test]
    fn it_outlives_any_talk_about_other_things() {
        let mut items = vec![typed(0, "#2 绿了就合")];
        items.extend((1..=9).map(|n| typed(n, "页脚的颜色改深一点")));
        assert_eq!(against(&kept(), URL, &items, &[]), None);
        items.push(typed(10, "先别合"));
        items.push(typed(11, "谢谢"));
        let no = against(&kept(), URL, &items, &[]);
        assert_eq!(no.as_deref(), Some("先别合"));
    }

    #[test]
    fn a_card_answered_since_counts_by_what_it_asks() {
        let items = [typed(0, "#2 绿了就合")];
        let undone = |body: &str, answer: &str| {
            against(&kept(), URL, &items, &[card(1, body, answer)]).is_some()
        };
        let other = "https://github.com/acme/app/pull/3";
        assert!(!undone("要不要加目录？", "加"));
        assert!(!undone(&format!("合并 {other} 吗？"), "先放着"));
        assert!(!undone(&format!("合并 {URL} 吗？"), "合并"));
        assert!(undone(&format!("合并 {URL} 吗？"), "先放着"));
        assert!(undone("要不要加目录？", "先别合"));
    }

    #[test]
    fn it_is_kept_through_a_restart_until_the_pr_is_merged() {
        let home = tempfile::tempdir().unwrap();
        let given = Given {
            source: "m_0".into(),
            at: NOW,
            solves: false,
            condition: Some("#2 绿了就合".into()),
            wish: None,
        };
        assert!(Green::new(home.path()).keep(URL, &given, "#2  绿了就合"));
        let green = Green::new(home.path());
        assert!(!green.keep(URL, &given, "#2 绿了就合"));
        assert_eq!(green.0.get(URL), Some(kept()));
        green.over(URL);
        assert_eq!(Green::new(home.path()).0.get(URL), None);
    }

    #[test]
    fn a_message_that_was_taken_back_holds_nothing() {
        let mut items = vec![typed(0, "#2 绿了就合")];
        assert!(stands(&kept(), &items, &[]));
        let mut gone = typed(1, "recalled m_0 stopped");
        (gone.kind, gone.origin) = (CaptainMessageKind::Event, Origin::System);
        items.push(gone);
        assert!(!stands(&kept(), &items, &[]));
        assert!(!stands(&kept(), &items[1..], &[]));
    }
}
