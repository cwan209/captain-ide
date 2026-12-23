use std::time::Duration;

use captain_core::domains::asks::AnswerParams;
use captain_core::{Ask, AskListParams, AskState, TaskIntent};
use captain_protocol::AskReason;

use super::super::landing::tests::Setup;
use super::super::unverified::{MERGE, is_offer, says_deliver};
use super::{RETRY, asks_again};
use crate::testkit::{set_intent, sh_git};

fn open(s: &Setup) -> Vec<Ask> {
    let p = AskListParams {
        state: Some(AskState::Open),
        ..AskListParams::default()
    };
    s.st.query(|c| c.ask_list(&p)).unwrap().items
}

/// Presses the button on the one open card, and waits until the daemon is done with it.
async fn try_again(s: &Setup, done: impl Fn() -> bool) {
    let card = open(s).pop().unwrap();
    assert_eq!(card.options, [RETRY]);
    let p = AnswerParams {
        id: card.id,
        text: RETRY.into(),
    };
    s.st.command_as("user", |c, ctx| c.ask_answer(ctx, &p))
        .unwrap();
    for _ in 0..600 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("nothing happened: {:?}", s.asks());
}

#[tokio::test]
async fn the_work_lands_once_the_way_is_clear_and_else_is_asked_about_again() {
    let s = Setup::new();
    crate::domain::Domain::start(std::sync::Arc::clone(&s.ship))
        .await
        .unwrap();
    let t = s.work("a", "a.txt", "a\n").await;
    std::fs::write(s.ws.join("README.md"), "mine\n").unwrap();
    s.pass(&t).await;
    try_again(&s, || !open(&s).is_empty()).await;
    assert!(open(&s)[0].body.contains("has uncommitted changes"));
    sh_git(&s.ws, &["checkout", "-q", "README.md"]);
    try_again(&s, || s.ws.join("a.txt").exists()).await;
    assert!(open(&s).is_empty());
}

/// A misspelled key beside `"pullRequest": "off"` opened a PR and pushed (12/23): the defaults took
/// over. Nothing goes out until the file can be read.
#[tokio::test]
async fn work_stays_here_while_the_git_settings_cannot_be_used() {
    let s = Setup::new();
    crate::domain::Domain::start(std::sync::Arc::clone(&s.ship))
        .await
        .unwrap();
    std::fs::create_dir_all(&s.home).unwrap();
    let config = s.home.join("config.json");
    std::fs::write(
        &config,
        r#"{"git": {"pullRequest": "off", "integraton": 1}}"#,
    )
    .unwrap();
    let t = s.work("a", "a.txt", "a\n").await;
    s.passed(&t);
    assert!(s.ship.ship(&t.id).await.is_err());
    let cards = open(&s);
    assert!(cards[0].body.contains("integraton"), "{}", cards[0].body);
    assert!(!s.ws.join("a.txt").exists());
    std::fs::write(&config, "{}").unwrap();
    try_again(&s, || s.ws.join("a.txt").exists()).await;
}

/// Exploratory C14 (12/23): the card was closed, and the daemon stopped before it began.
#[tokio::test]
async fn an_answer_the_last_daemon_did_not_get_to_is_carried_out_by_the_next() {
    let s = Setup::new();
    let t = s.work("a", "a.txt", "a\n").await;
    std::fs::write(s.ws.join("README.md"), "mine\n").unwrap();
    s.pass(&t).await;
    assert!(s.ship.unheard().unwrap().done.is_empty());
    let p = AnswerParams {
        id: open(&s).pop().unwrap().id,
        text: RETRY.into(),
    };
    s.st.command_as("user", |c, ctx| c.ask_answer(ctx, &p))
        .unwrap();

    assert_eq!(s.next_daemon().unheard().unwrap().done, vec![t.id]);
    assert!(s.next_daemon().unheard().unwrap().done.is_empty());
}

/// A card is known by its reason however it is worded, and one an older daemon left open by its text.
#[tokio::test]
async fn the_cards_of_unlanded_work_are_known_by_their_reason() {
    let s = Setup::new();
    let a = s.work("a", "a.txt", "a\n").await;
    set_intent(&s.st, &a.id, TaskIntent::Done);
    s.ship.ship(&a.id).await.unwrap();
    let offer = open(&s).pop().unwrap();
    std::fs::write(s.ws.join("README.md"), "mine\n").unwrap();
    let b = s.work("b", "b.txt", "b\n").await;
    s.pass(&b).await;
    let blocked = open(&s).into_iter().find(|c| c.id != offer.id).unwrap();
    assert!(offer.is_for(AskReason::WorkOffered) && blocked.is_for(AskReason::WorkNotDelivered));
    assert!(is_offer(&offer) && !is_offer(&blocked));

    let answered = |card: &Ask, text: &str| Ask {
        answer: Some(text.into()),
        ..card.clone()
    };
    for (card, text) in [(&offer, MERGE), (&blocked, RETRY)] {
        let mut card = answered(card, text);
        let words = std::mem::replace(&mut card.body, "Said in other words.".into());
        assert!(asks_again(&card), "{words}");
        assert_eq!(says_deliver(&card), text == MERGE);
        card.reason = None;
        assert!(!asks_again(&card), "nothing tells what it is");
        card.body = words;
        assert!(asks_again(&card), "from an older daemon");
    }
}
