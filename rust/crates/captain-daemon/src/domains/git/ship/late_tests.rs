use std::path::Path;
use std::sync::{Arc, Mutex};

use super::super::landing::tests::Setup;
use super::super::unverified::MERGE;
use super::CheckAgain;
use crate::testkit::{commit_file, sh_git};
use captain_core::TaskIntent;

#[tokio::test]
async fn a_commit_after_the_check_is_checked_before_it_lands() {
    let s = Setup::new();
    let t = s.work("a", "a.txt", "a\n").await;
    s.wt.pin_checked(&s.ws, &t.id).await.unwrap();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let heard = Arc::clone(&asked);
    let _sub = s.rt.bus.on(move |c: &CheckAgain| {
        heard.lock().unwrap().push(c.0.clone());
    });
    let dir = s.wt.path_for(&t.id);
    commit_file(Path::new(&dir), "late.txt", "nobody saw this");
    s.pass(&t).await;
    assert!(!s.ws.join("a.txt").exists() && !s.ws.join("late.txt").exists());
    let now = s.st.query(|c| c.task_row(&t.id)).unwrap();
    assert_eq!(now.intent, TaskIntent::Verify);
    assert_eq!(
        asked.lock().unwrap().as_slice(),
        std::slice::from_ref(&t.id)
    );
    // The check that passes this time saw it.
    s.wt.pin_checked(&s.ws, &t.id).await.unwrap();
    s.pass(&t).await;
    assert!(s.ws.join("late.txt").exists());
}

#[tokio::test]
async fn catching_up_or_rebasing_is_no_new_work() {
    let s = Setup::new();
    let t = s.work("a", "a.txt", "a\n").await;
    s.wt.pin_checked(&s.ws, &t.id).await.unwrap();
    commit_file(&s.ws, "other.txt", "landed first");
    sh_git(Path::new(&s.wt.path_for(&t.id)), &["rebase", "-q", "main"]);
    commit_file(&s.ws, "third.txt", "and this");
    s.pass(&t).await;
    assert_eq!(s.on_main("a.txt"), "a");
}

#[tokio::test]
async fn an_answer_covers_only_what_was_there_when_asked() {
    let s = Setup::new();
    let t = s.work("a", "a.txt", "a\n").await;
    s.done_by_hand(&t).await;
    commit_file(Path::new(&s.wt.path_for(&t.id)), "late.txt", "later");
    s.answer(MERGE).await;
    assert!(!s.ws.join("a.txt").exists());
    let cards = s.open_cards();
    assert_eq!(cards.len(), 1);
    let said = cards[0]
        .body
        .split_once("not in main. Added since you were asked: `");
    assert!(said.is_some(), "{}", cards[0].body);
    s.answer(MERGE).await;
    assert!(s.ws.join("late.txt").exists());
    assert!(s.open_cards().is_empty());
}
