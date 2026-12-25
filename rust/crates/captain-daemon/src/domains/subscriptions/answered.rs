//! The card "new comment by @ana" once the person has answered on that PR through Quoll: it stayed
//! until the merge, up to nine minutes, with nothing left to do (real Claude, 12/25).

use std::collections::BTreeSet;

use captain_core::domains::asks::DismissParams;
use captain_core::{Ask, AskKind, AskListParams, AskState, Core};
use captain_protocol::CaptainError;
use serde_json::Value;

use super::pr_links::prs_in;
use crate::store::Store;

/// The card's address may go on to the comment itself, `#issuecomment-…`: with the whole address
/// compared, no such card ever closed (real Claude, 12/25).
fn is_comment_on(a: &Ask, url: &str) -> bool {
    let there = comment_at(a).and_then(|at| prs_in(at).into_iter().next());
    there.is_some_and(|(key, _)| prs_in(url).first().is_some_and(|(pr, _)| *pr == key))
}

/// The address on a card about a comment or a review.
fn comment_at(a: &Ask) -> Option<&str> {
    let mut lines = a.body.lines();
    let first = lines.next().unwrap_or_default();
    let about = a.kind == AskKind::Event
        && a.author.starts_with("source:")
        && [": new comment by @", ": new review by @"]
            .iter()
            .any(|w| first.contains(w));
    lines.next().filter(|_| about)
}

/// One comment or review of the PR, as far as it says whose answer it is.
struct Said {
    at: String,
    author: String,
    url: String,
    body: String,
    /// The threads on the code it began or wrote in.
    threads: BTreeSet<u64>,
}

impl Said {
    fn of(v: &Value) -> Option<Self> {
        let of = |key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
        let inline = v.get("inline").and_then(Value::as_array);
        let thread = |c: &Value| c.get("thread").or(c.get("id")).and_then(Value::as_u64);
        Some(Self {
            at: of("at")?,
            author: of("author")?,
            url: of("url")?,
            body: of("body").unwrap_or_default(),
            threads: inline.into_iter().flatten().filter_map(thread).collect(),
        })
    }

    /// Whether it calls `who` by their login, `@ana`.
    fn names(&self, who: &str) -> bool {
        let is_end = |c: char| !(c.is_alphanumeric() || c == '-');
        let body = self.body.to_lowercase();
        let who = format!("@{}", who.to_lowercase());
        body.match_indices(&who)
            .any(|(i, _)| body[i + who.len()..].chars().next().is_none_or(is_end))
    }

    /// Whether it is certainly the answer to `to`: written in its thread, or to its author by name.
    fn is_for(&self, to: &Self) -> bool {
        self.at > to.at && (!self.threads.is_disjoint(&to.threads) || self.names(&to.author))
    }
}

/// Whether the comment that the card `a` is about has an answer on GitHub, by the PR as last read:
/// the login that Quoll polls with wrote in its thread, or to its author by name, or else wrote
/// next. An agent answers there itself when the person says so, and the person can too; the card
/// stayed (real Claude, 12/25). With somebody else's words right before it that nobody answered, it
/// is not clear whose the answer is for.
pub fn has_answer(a: &Ask, pr: &Value) -> bool {
    let (Some(url), Some(viewer), Some(comments)) = (
        comment_at(a),
        pr.get("viewer").and_then(Value::as_str),
        pr.get("comments").and_then(Value::as_array),
    ) else {
        return false;
    };
    let mut said: Vec<Said> = comments.iter().filter_map(Said::of).collect();
    said.sort_by(|a, b| (&a.at, &a.url).cmp(&(&b.at, &b.url)));
    let Some(card) = said.iter().find(|s| s.url == url) else {
        return false;
    };
    let who = &card.author;
    let (own, theirs): (Vec<&Said>, Vec<&Said>) = said.iter().partition(|s| s.author == viewer);
    if who == viewer {
        return false;
    }
    if own.iter().any(|o| o.is_for(card)) {
        return true;
    }
    // What is certainly between others says nothing about this one.
    let of_others = |s: &Said| {
        let other = |t: &&&Said| t.author != *who;
        if s.author == viewer {
            theirs.iter().filter(other).any(|t| s.is_for(t))
        } else {
            s.author != *who && own.iter().any(|o| o.is_for(s))
        }
    };
    let left: Vec<&Said> = said.iter().filter(|s| !of_others(s)).collect();
    let Some(at) = left.iter().position(|s| s.url == url) else {
        return false;
    };
    let before = at.checked_sub(1).map(|i| &left[i].author);
    let next = left[at + 1..].iter().map(|s| &s.author).find(|w| *w != who);
    next.is_some_and(|w| w == viewer) && before.is_none_or(|w| w == viewer || w == who)
}

/// Who wrote on the PR `key` what still stands on a card before the person.
pub fn waiting_on(c: &Core, key: &str) -> Result<Vec<String>, CaptainError> {
    let open = c.ask_all(&AskListParams {
        state: Some(AskState::Open),
        route_to: Some("user".into()),
        ..AskListParams::default()
    })?;
    let about = |a: &&Ask| {
        let there = comment_at(a).map(prs_in).unwrap_or_default();
        there.first().is_some_and(|(pr, _)| pr == key)
    };
    let who = |a: &Ask| {
        let (_, who) = a.body.lines().next()?.rsplit_once(" by @")?;
        // Agents read it as Quoll's words: a login, and nothing else that stands there.
        let end = who.find(|c: char| !(c.is_ascii_alphanumeric() || c == '-'));
        Some(who[..end.unwrap_or(who.len())].to_owned()).filter(|w| !w.is_empty())
    };
    let all: BTreeSet<String> = open.iter().filter(about).filter_map(who).collect();
    Ok(all.into_iter().collect())
}

/// Closes the card about a comment on the PR at `url`, which has an answer now. With several it is
/// not clear whose the answer is for, and they stay.
pub fn close_answered(store: &Store, url: &str) -> Result<(), CaptainError> {
    let open = store.query(|c| {
        c.ask_all(&AskListParams {
            state: Some(AskState::Open),
            route_to: Some("user".into()),
            ..AskListParams::default()
        })
    })?;
    let mut about = open.iter().filter(|a| is_comment_on(a, url));
    let (Some(card), None) = (about.next(), about.next()) else {
        return Ok(());
    };
    let p = DismissParams {
        id: card.id.clone(),
        reason: Some("answered on GitHub (closed by the daemon)".into()),
    };
    store.command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use captain_core::domains::asks::CreateAskParams;
    use serde_json::json;

    use super::*;
    use crate::testkit::{runtime, store};

    #[test]
    fn who_wrote_next_on_github_has_answered() {
        let at = format!("{URL}#issuecomment-2");
        let card: Ask = serde_json::from_value(json!({
            "id": "a_1", "seq": 1, "author": "source:s_1", "kind": "event", "state": "open",
            "body": format!("PR acme/app#7: new comment by @ana\n{at}\n<<<external\nWhy?"),
            "routeTo": "user", "createdAt": "2026-12-25T00:00:00.000Z",
        }))
        .unwrap();
        // The second is the one on the card.
        let answered = |who: &[&str]| {
            let comments: Vec<_> = (1..)
                .zip(who)
                .map(|(n, w)| json!({"at": format!("2026-12-25T00:0{n}:00Z"), "author": w, "url": format!("{URL}#issuecomment-{n}")}))
                .collect();
            has_answer(&card, &json!({"viewer": "luke", "comments": comments}))
        };
        assert!(answered(&["luke", "ana", "luke"]));
        assert!(answered(&["ana", "ana", "ana", "luke"]));
        assert!(!answered(&["luke", "ana"]));
        assert!(!answered(&["ben", "ana", "luke"]), "for ben or for ana");
        assert!(!answered(&["luke", "ana", "ben", "luke"]));
        assert!(!answered(&["luke"]), "not read yet");
    }

    /// Real Claude, 12/25: both had their answer, and both cards stayed until the merge.
    #[test]
    fn a_thread_and_a_name_say_whose_the_answer_is() {
        let said = |n: u8, who: &str, body: &str, inline: Value| {
            json!({"at": format!("2026-12-25T00:0{n}:00Z"), "author": who, "body": body,
                "url": format!("{URL}#c-{n}"), "inline": inline})
        };
        let answered = |n: u8, comments: &[Value]| {
            let card: Ask = serde_json::from_value(json!({
                "id": "a_1", "seq": 1, "author": "source:s_1", "kind": "event", "state": "open",
                "body": format!("PR acme/app#7: new review by @x\n{URL}#c-{n}\n<<<external\nWhy?"),
                "routeTo": "user", "createdAt": "2026-12-25T00:00:00.000Z",
            }))
            .unwrap();
            has_answer(&card, &json!({"viewer": "luke", "comments": comments}))
        };
        let mira = said(1, "mira", "How many?", json!([]));
        let tom = said(2, "tom", "", json!([{"id": 21, "reply": false}]));
        let to_tom = said(
            3,
            "luke",
            "",
            json!([{"id": 31, "reply": true, "thread": 21}]),
        );
        let plain = said(4, "luke", "Two.", json!([]));
        let only_tom = [mira.clone(), tom.clone(), to_tom.clone()];
        assert!(answered(2, &only_tom) && !answered(1, &only_tom));
        let both = [mira.clone(), tom.clone(), to_tom, plain.clone()];
        assert!(answered(2, &both) && answered(1, &both));
        let unclear = [mira.clone(), tom.clone(), plain];
        assert!(!answered(1, &unclear) && !answered(2, &unclear));
        let named = [mira, tom, said(3, "luke", "@Mira: two.", json!([]))];
        assert!(answered(1, &named) && !answered(2, &named));
        let longer = said(1, "tom", "x", json!([]));
        let to_another = said(2, "luke", "@tom-b yes", json!([]));
        assert!(!to_another.is_null() && !Said::of(&to_another).unwrap().names("tom"));
        assert!(
            answered(1, &[longer, to_another]),
            "it is the next one all the same"
        );
    }

    const URL: &str = "https://github.com/acme/app/pull/7";

    #[test]
    fn an_answer_closes_the_one_card_about_a_comment_there() {
        let rt = runtime();
        let s = store(&rt);
        let card = |what: &str, url: &str| {
            let p = CreateAskParams {
                body: format!("PR acme/app#7: {what}\n{url}\n<<<external\nWhy?"),
                kind: Some(AskKind::Event),
                route_to: Some("user".into()),
                ..CreateAskParams::default()
            };
            let made = s.command_as("source:s_1", |c, ctx| c.ask_create(ctx, &p));
            made.unwrap().ask.id
        };
        let is_open = |id: &str| s.query(|c| c.ask_get(id)).unwrap().ask.state == AskState::Open;
        let (ci, other) = (
            card("CI failed on 0f3a", URL),
            card("new comment by @ana", &format!("{URL}1")),
        );
        let ana = card("new comment by @ana", &format!("{URL}#issuecomment-31"));
        close_answered(&s, URL).unwrap();
        assert!(!is_open(&ana));
        assert!(is_open(&ci) && is_open(&other));

        let waits = || s.query(|c| waiting_on(c, "acme/app#7")).unwrap();
        assert!(waits().is_empty());
        let (ana, ben) = (
            card("new comment by @ana", URL),
            card("new review by @ben", &format!("{URL}#pullrequestreview-5")),
        );
        assert_eq!(waits(), ["ana", "ben"]);
        close_answered(&s, URL).unwrap();
        assert!(is_open(&ana) && is_open(&ben));
    }
}
