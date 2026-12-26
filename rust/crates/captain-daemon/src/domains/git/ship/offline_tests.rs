use std::time::{Duration, Instant};

use captain_core::domains::asks::DismissParams;
use captain_core::domains::tasks::IdParams;

use super::super::landing::tests::Setup;
use super::super::retry::RETRY;
use super::{KEEPS_TRYING, PAUSES, is_offline, waits_for_network};
use crate::testkit::sh_git;

/// Nothing listens there, so git cannot connect.
const NOWHERE: &str = "git://127.0.0.1:1/a/b.git";
const LATER: Duration = Duration::from_secs(3600);

async fn until(done: impl Fn() -> bool) {
    for _ in 0..600 {
        if done() {
            return;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("nothing happened");
}

#[test]
fn only_a_network_that_is_away_is_waited_for() {
    for why in [
        "fatal: unable to access 'https://github.com/a/b.git/': Could not resolve host: github.com",
        "ssh: connect to host github.com port 22: Operation timed out\nfatal: Could not read from remote repository.",
        "error connecting to api.github.com\ncheck your internet connection",
        "Post \"https://api.github.com/graphql\": dial tcp: lookup api.github.com: no such host",
        "HTTP 502: Bad Gateway (https://api.github.com/graphql)",
        "GraphQL: API rate limit exceeded for user ID 1.",
    ] {
        assert!(is_offline(why), "{why}");
    }
    for why in [
        "! [rejected] captain/t_1 -> captain/t_1 (non-fast-forward)",
        "git@github.com: Permission denied (publickey).\nfatal: Could not read from remote repository.",
        "fatal: unable to access 'https://github.com/a/b.git/': The requested URL returned error: 403",
        "fatal: Authentication failed for 'https://github.com/a/b.git/'",
        "! [remote rejected] x -> x (connection refused by a hook)",
        "GraphQL: No commits between main and captain/t_1",
        "",
    ] {
        assert!(!is_offline(why), "{why}");
    }
}

#[tokio::test]
async fn it_goes_out_by_itself_once_the_network_is_back() {
    let s = Setup::new();
    let t = s.work("a", "a.txt", "a\n").await;
    sh_git(&s.ws, &["remote", "add", "origin", NOWHERE]);
    s.pass(&t).await;
    assert!(s.asks().is_empty(), "{:?}", s.asks());
    assert!(s.ship.saved.get(&t.id).is_some(), "a new daemon goes on");

    s.ship.send_waiting(Instant::now());
    assert!(s.ship.waits.is_waiting(&t.id), "not yet");

    back(&s);
    let origin = s.home.join("origin.git");
    s.ship.send_waiting(Instant::now() + LATER);
    until(|| s.ship.saved.get(&t.id).is_none()).await;
    let branch = format!("refs/heads/{}", s.wt.branch_of(&t.id));
    assert_eq!(sh_git(&origin, &["rev-parse", &branch]).len(), 40);
    assert!(s.asks().is_empty(), "{:?}", s.asks());
}

/// Tries until the card is there.
async fn away(s: &Setup) -> captain_core::Task {
    let t = s.work("a", "a.txt", "a\n").await;
    sh_git(&s.ws, &["remote", "add", "origin", NOWHERE]);
    s.pass(&t).await;
    for _ in 1..PAUSES.len() {
        s.ship.ship(&t.id).await.unwrap();
    }
    assert!(s.asks().is_empty(), "{:?}", s.asks());
    s.ship.ship(&t.id).await.unwrap();
    assert_eq!(s.asks().len(), 1);
    assert!(s.asks()[0].contains("Could not push"));
    assert!(s.asks()[0].ends_with(KEEPS_TRYING));
    t
}

fn back(s: &Setup) {
    let origin = s.home.join("origin.git");
    sh_git(&s.ws, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    sh_git(
        &s.ws,
        &["remote", "set-url", "origin", origin.to_str().unwrap()],
    );
}

#[tokio::test]
async fn behind_the_card_it_goes_on_and_closes_the_card_once_the_work_is_out() {
    let s = Setup::new();
    let t = away(&s).await;
    for _ in 0..3 {
        s.ship.ship(&t.id).await.unwrap();
    }
    assert_eq!(s.asks().len(), 1, "one card for one outage");
    assert!(s.ship.waits.is_waiting(&t.id));
    assert!(s.ship.saved.get(&t.id).is_some(), "a new daemon goes on");

    back(&s);
    s.ship.send_waiting(Instant::now() + LATER);
    until(|| s.open_cards().is_empty()).await;
    assert!(s.ship.saved.get(&t.id).is_none());
    let branch = format!("refs/heads/{}", s.wt.branch_of(&t.id));
    let origin = s.home.join("origin.git");
    assert_eq!(sh_git(&origin, &["rev-parse", &branch]).len(), 40);
}

#[tokio::test]
async fn try_again_is_answered_and_a_closed_card_stays_closed() {
    let s = Setup::new();
    let t = away(&s).await;
    s.answer(RETRY).await;
    assert_eq!(s.asks().len(), 2);
    assert_eq!(s.open_cards().len(), 1);

    let p = DismissParams {
        id: s.open_cards()[0].id.clone(),
        reason: None,
    };
    s.st.command_as("user", |c, ctx| c.ask_dismiss(ctx, &p))
        .unwrap();
    s.ship.ship(&t.id).await.unwrap();
    assert!(s.open_cards().is_empty());
    assert!(s.ship.waits.is_waiting(&t.id), "the tries go on");
}

#[tokio::test]
async fn another_reason_takes_the_place_of_the_network() {
    let s = Setup::new();
    let t = away(&s).await;
    s.ship
        .not_sent(&t, "Could not push x to origin: Authentication failed")
        .unwrap();
    s.ship.waits.stop(&t.id);
    s.ship.close_offline_cards(&t).unwrap();
    let left = s.open_cards();
    assert_eq!(left.len(), 1);
    assert!(left[0].body.contains("Authentication failed"));
}

#[tokio::test]
async fn an_archived_task_is_not_tried_for_ever() {
    let s = Setup::new();
    let t = away(&s).await;
    let p = IdParams::new(t.id.clone());
    s.st.command_as("user", |c, ctx| c.task_archive(ctx, &p))
        .unwrap();
    s.ship.ship(&t.id).await.unwrap();
    assert!(!s.ship.waits.is_waiting(&t.id));
    assert!(s.ship.saved.get(&t.id).is_none());
}

const SIGNED_OUT: &str = "Pushed x, but gh could not open a PR: To get started with GitHub CLI, please run:  gh auth login";

/// Two finished tasks that could not go out without a sign-in; the first has the card.
async fn signed_out(s: &Setup) -> [captain_core::Task; 2] {
    let two = [
        s.work("a", "a.txt", "a\n").await,
        s.work("b", "b.txt", "b\n").await,
    ];
    sh_git(&s.ws, &["remote", "add", "origin", NOWHERE]);
    for t in &two {
        s.pass(t).await;
        s.ship.not_sent(t, SIGNED_OUT).unwrap();
    }
    two
}

#[tokio::test]
async fn one_card_asks_to_sign_in_and_then_every_task_goes_out() {
    let s = Setup::new();
    let [a, b] = signed_out(&s).await;
    s.ship.not_sent(&b, SIGNED_OUT).unwrap();
    let cards = s.open_cards();
    assert_eq!(cards.len(), 1, "{cards:?}");
    // What waits for the merge of either does not hear that no PR comes.
    for t in [&a, &b] {
        let past = s.st.query(|c| c.task_past(&t.id)).unwrap();
        assert!(past.iter().any(|i| waits_for_network(&i.text)), "{past:?}");
    }
    assert_eq!(cards[0].task_id.as_ref(), Some(&a.id));
    assert!(cards[0].body.ends_with(KEEPS_TRYING));
    assert!(s.ship.waits.is_waiting(&b.id));
    assert!(s.ship.saved.get(&b.id).is_some(), "a new daemon goes on");

    back(&s);
    // Long before the second is tried again by itself.
    s.ship
        .send_waiting(Instant::now() + super::SIGN_IN + Duration::from_secs(1));
    until(|| s.open_cards().is_empty()).await;
    until(|| {
        s.ship.send_waiting(Instant::now());
        s.ship.saved.get(&b.id).is_none()
    })
    .await;
    let origin = s.home.join("origin.git");
    for t in [&a, &b] {
        let branch = format!("refs/heads/{}", s.wt.branch_of(&t.id));
        assert_eq!(sh_git(&origin, &["rev-parse", &branch]).len(), 40);
    }
    assert!(s.open_cards().is_empty(), "{:?}", s.open_cards());
}

#[tokio::test]
async fn the_card_about_the_sign_in_moves_on_when_its_task_is_put_away() {
    let s = Setup::new();
    let [a, b] = signed_out(&s).await;
    let p = DismissParams {
        id: s.open_cards()[0].id.clone(),
        reason: None,
    };
    s.st.command_as("system", |c, ctx| c.ask_dismiss(ctx, &p))
        .unwrap();
    s.ship.not_sent(&b, SIGNED_OUT).unwrap();
    let cards = s.open_cards();
    assert_eq!(cards.len(), 1);
    assert_eq!(cards[0].task_id.as_ref(), Some(&b.id));

    // The person closed it: they know, and no other task asks again.
    let p = DismissParams {
        id: cards[0].id.clone(),
        reason: None,
    };
    s.st.command_as("user", |c, ctx| c.ask_dismiss(ctx, &p))
        .unwrap();
    s.ship.not_sent(&a, SIGNED_OUT).unwrap();
    assert!(s.open_cards().is_empty());
    assert!(s.ship.waits.is_waiting(&a.id), "the tries go on");
}
