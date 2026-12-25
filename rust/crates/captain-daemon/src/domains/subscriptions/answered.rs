//! The card "new comment by @ana" once the person has answered on that PR through Quoll: it stayed
//! until the merge, up to nine minutes, with nothing left to do (real Claude, 12/25).

use captain_core::domains::asks::DismissParams;
use captain_core::{Ask, AskKind, AskListParams, AskState};
use captain_protocol::CaptainError;

use super::pr_links::prs_in;
use crate::store::Store;

/// The card's address may go on to the comment itself, `#issuecomment-…`: with the whole address
/// compared, no such card ever closed (real Claude, 12/25).
fn is_comment_on(a: &Ask, url: &str) -> bool {
    let mut lines = a.body.lines();
    let first = lines.next().unwrap_or_default();
    a.kind == AskKind::Event
        && a.author.starts_with("source:")
        && [": new comment by @", ": new review by @"]
            .iter()
            .any(|w| first.contains(w))
        && prs_in(url).first().is_some_and(|(pr, _)| {
            let there = prs_in(lines.next().unwrap_or_default());
            there.first().is_some_and(|(key, _)| key == pr)
        })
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

    use super::*;
    use crate::testkit::{runtime, store};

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
