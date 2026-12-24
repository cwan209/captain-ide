use std::time::Duration;

use super::super::landing::tests::Setup;
use super::*;
use crate::domains::git::send_back::logged;
use crate::testkit::{create, set_intent, sh_git};

impl Setup {
    /// What the next daemon does when it starts, until all of it is done.
    async fn restarted(&self) {
        let pending: HashSet<String> = self.ship.saved.load().into_keys().collect();
        let done = self.ship.finished_before(&pending);
        Arc::clone(&self.ship).finish_shipping(pending, done).await;
        assert!(!self.home.join("landing-in-flight.json").exists());
    }

    fn landings(&self, t: &Task) -> Vec<String> {
        let mut notes = logged(&self.st, &t.id).unwrap();
        notes.retain(|n| n.contains("No PR host: merged "));
        notes
    }
}

#[tokio::test]
async fn a_task_the_last_daemon_was_shipping_lands_once() {
    let s = Setup::new();
    let a = s.work("a", "a.txt", "a\n").await;
    s.passed(&a);
    s.ship.begun(&a.id);
    crate::domain::Domain::start(Arc::clone(&s.ship))
        .await
        .unwrap();
    for _ in 0..600 {
        if !s.home.join("landing-in-flight.json").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(s.on_main("a.txt"), "a");
    s.restarted().await;
    assert_eq!(s.landings(&a).len(), 1);
    assert!(s.asks().is_empty(), "{:?}", s.asks());
}

#[tokio::test]
async fn a_landing_that_was_made_but_not_written_down_is_written_down() {
    let s = Setup::new();
    let origin = s.home.join("origin.git");
    let origin = origin.to_str().unwrap();
    sh_git(&s.ws, &["init", "-q", "--bare", origin]);
    sh_git(&s.ws, &["remote", "add", "origin", origin]);
    let a = s.work("a", "a.txt", "a\n").await;
    s.passed(&a);
    let branch = s.wt.branch_of(&a.id);
    let before = sh_git(&s.ws, &["rev-parse", "main"]);
    let tip = sh_git(&s.ws, &["rev-parse", &branch]);
    s.ship.begun(&a.id);
    s.ship.landing_now(&a, &s.ws, "main", &tip).await.unwrap();
    sh_git(&s.ws, &["merge", "-q", "--ff-only", &branch]);

    s.restarted().await;
    let notes = s.landings(&a);
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert!(notes[0].contains(&before) && notes[0].contains("Pushed main to origin"));
    assert_eq!(sh_git(&s.ws, &["rev-parse", "main"]), tip);
    assert_eq!(sh_git(Path::new(origin), &["rev-parse", "main"]), tip);
    assert!(s.asks().is_empty(), "{:?}", s.asks());
}

#[tokio::test]
async fn a_task_reopened_before_the_restart_does_not_land() {
    let s = Setup::new();
    let a = s.work("a", "a.txt", "a\n").await;
    s.passed(&a);
    s.ship.begun(&a.id);
    set_intent(&s.st, &a.id, TaskIntent::Todo);
    let before = sh_git(&s.ws, &["rev-parse", "main"]);
    s.restarted().await;
    assert_eq!(sh_git(&s.ws, &["rev-parse", "main"]), before);
    assert!(s.asks().is_empty());
}

#[tokio::test]
async fn tasks_an_older_daemon_left_behind_are_named_on_one_card_once() {
    let s = Setup::new();
    let landed = s.work("landed", "landed.txt", "x\n").await;
    s.pass(&landed).await;
    let (a, b) = (
        s.work("left a", "a.txt", "a\n").await,
        s.work("left b", "b.txt", "b\n").await,
    );
    let squashed = s.work("squashed", "s.txt", "s\n").await;
    let open = s.work("open", "o.txt", "o\n").await;
    for t in [&a, &b, &squashed] {
        s.passed(t);
    }
    sh_git(
        &s.ws,
        &["merge", "-q", "--squash", &s.wt.branch_of(&squashed.id)],
    );
    sh_git(&s.ws, &["commit", "-qm", "by hand"]);
    // Asked about already, by any version.
    let blocked = s.work("blocked", "c.txt", "c\n").await;
    s.passed(&blocked);
    s.ship.ask(&blocked, "Could not push").unwrap();
    let main = sh_git(&s.ws, &["rev-parse", "main"]);

    s.restarted().await;
    s.restarted().await;
    let cards: Vec<String> = s.asks();
    let cards: Vec<&String> = cards.iter().filter(|c| c.contains("An earlier")).collect();
    assert_eq!(cards.len(), 1, "{cards:?}");
    for t in [&a, &b] {
        assert!(cards[0].contains(&by_hand(&s.ws, &s.wt.branch_of(&t.id))));
    }
    for t in [&landed, &squashed, &open, &blocked] {
        assert!(!cards[0].contains(&t.id), "{}", t.title);
    }
    assert_eq!(sh_git(&s.ws, &["rev-parse", "main"]), main);

    // Reopened, done again and left behind again: news.
    set_intent(&s.st, &a.id, TaskIntent::Todo);
    s.passed(&a);
    s.restarted().await;
    let again = s.asks().iter().filter(|c| c.contains("An earlier")).count();
    assert_eq!(again, 2);
}

#[tokio::test]
async fn a_failure_while_shipping_becomes_a_card() {
    let s = Setup::new();
    let t = create(&s.st, serde_json::json!({"title": "t"}));
    s.ship.failed(&t, "git broke").unwrap();
    assert!(s.asks()[0].contains("could not deliver it: git broke."));
}
