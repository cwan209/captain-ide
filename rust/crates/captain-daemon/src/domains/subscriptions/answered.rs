//! The card "new comment by @ana" once the person has answered on that PR through Quoll: it stayed
//! until the merge, up to nine minutes, with nothing left to do (real Claude, 12/25).

use captain_core::domains::asks::DismissParams;
use captain_core::{Ask, AskKind, AskListParams, AskState};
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

/// Whether the comment that the card `a` is about has an answer on GitHub, by the PR as last read:
/// the login that Quoll polls with wrote next. An agent answers there itself when the person says
/// so, and the person can too; the card stayed (real Claude, 12/25). With somebody else's words
/// right before it, it is not clear whose the answer is for.
pub fn has_answer(a: &Ask, pr: &Value) -> bool {
    let of = |v: &Value, key: &str| v.get(key).and_then(Value::as_str).map(str::to_owned);
    let (Some(url), Some(viewer), Some(comments)) = (
        comment_at(a),
        of(pr, "viewer"),
        pr.get("comments").and_then(Value::as_array),
    ) else {
        return false;
    };
    let mut said: Vec<_> = comments
        .iter()
        .filter_map(|c| Some((of(c, "at")?, of(c, "author")?, of(c, "url")?)))
        .collect();
    said.sort();
    let Some(at) = said.iter().position(|(_, _, u)| u == url) else {
        return false;
    };
    let who = &said[at].1;
    let before = at.checked_sub(1).map(|i| &said[i].1);
    let next = said[at + 1..].iter().map(|s| &s.1).find(|w| *w != who);
    *who != viewer && next == Some(&viewer) && before.is_none_or(|w| *w == viewer || w == who)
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

        let (ana, ben) = (
            card("new comment by @ana", URL),
            card("new review by @ben", &format!("{URL}#pullrequestreview-5")),
        );
        close_answered(&s, URL).unwrap();
        assert!(is_open(&ana) && is_open(&ben));
    }
}
