use std::time::Duration;

use captain_core::domains::asks::AnswerParams;
use captain_core::{Ask, AskListParams, AskState};

use super::super::landing::tests::Setup;
use super::RETRY;
use crate::testkit::sh_git;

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
    for _ in 0..200 {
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
