use std::time::{Duration, Instant};

use captain_core::AskListParams;
use captain_core::domains::asks::DismissParams;

use super::super::landing::tests::Setup;
use super::{PAUSES, is_offline};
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

    let origin = s.home.join("origin.git");
    sh_git(&s.ws, &["init", "-q", "--bare", origin.to_str().unwrap()]);
    sh_git(
        &s.ws,
        &["remote", "set-url", "origin", origin.to_str().unwrap()],
    );
    s.ship.send_waiting(Instant::now() + LATER);
    until(|| s.ship.saved.get(&t.id).is_none()).await;
    let branch = format!("refs/heads/{}", s.wt.branch_of(&t.id));
    assert_eq!(sh_git(&origin, &["rev-parse", &branch]).len(), 40);
    assert!(s.asks().is_empty(), "{:?}", s.asks());
}

#[tokio::test]
async fn the_card_comes_after_the_last_try_and_at_once_when_the_person_tried() {
    let s = Setup::new();
    let t = s.work("a", "a.txt", "a\n").await;
    sh_git(&s.ws, &["remote", "add", "origin", NOWHERE]);
    s.pass(&t).await;
    for _ in 1..PAUSES.len() {
        s.ship.waits.take_due(Instant::now() + LATER);
        s.ship.ship(&t.id).await.unwrap();
    }
    assert!(s.asks().is_empty(), "{:?}", s.asks());
    s.ship.ship(&t.id).await.unwrap();
    assert_eq!(s.asks().len(), 1);
    assert!(s.asks()[0].contains("Could not push"));
    assert!(s.ship.saved.get(&t.id).is_none());

    // Closed first: a second card that says the same as an open one is never made.
    let card = s.st.query(|c| c.ask_list(&AskListParams::default()));
    let p = DismissParams {
        id: card.unwrap().items[0].id.clone(),
        reason: None,
    };
    s.st.command_as("user", |c, ctx| c.ask_dismiss(ctx, &p))
        .unwrap();
    s.ship.waits.begin_last(&t.id);
    s.ship.ship(&t.id).await.unwrap();
    assert_eq!(s.asks().len(), 2);
}
