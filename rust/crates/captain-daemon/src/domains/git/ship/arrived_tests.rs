use std::path::Path;
use std::sync::Arc;

use captain_core::{Task, TaskIntent};
use serde_json::json;

use super::super::landing::tests::Setup;
use super::super::unverified::MERGE;
use crate::testkit::{commit_file, create, set_intent};

impl Setup {
    async fn kid(&self, parent: &Task, file: &str) -> Task {
        let t = create(&self.st, json!({"title": file, "parentId": parent.id}));
        let w = self.wt.ensure(&t.id).await.unwrap();
        commit_file(Path::new(&w.path), file, "k\n");
        t
    }

    async fn ends(&self, kid: &Task) {
        set_intent(&self.st, &kid.id, TaskIntent::Done);
        self.ship.ship(&kid.id).await.unwrap();
        self.ship.arrived(&kid.id).await.unwrap();
    }
}

#[tokio::test]
async fn work_that_ends_after_its_tree_was_ticked_off_is_offered() {
    let s = Setup::new();
    let top = create(&s.st, json!({"title": "top"}));
    let mid = create(&s.st, json!({"title": "mid", "parentId": top.id}));
    let (a, b) = (s.kid(&mid, "a.txt").await, s.kid(&top, "b.txt").await);
    set_intent(&s.st, &mid.id, TaskIntent::Done);
    s.done_by_hand(&top).await;
    // Only what the unfinished ones have committed is named so far.
    assert_eq!(s.open_cards().len(), 1);
    assert!(s.open_cards()[0].options.is_empty());

    s.ends(&a).await;
    assert_eq!(s.open_cards().len(), 1);
    assert_eq!(s.open_cards()[0].options, [MERGE]);
    assert_eq!(s.open_cards()[0].task_id.as_ref(), Some(&top.id));
    // One card for the tree, not one for each subtask.
    s.ends(&b).await;
    assert_eq!(s.open_cards().len(), 1);
    // The second came after the card, so it is named before anything lands.
    s.answer(MERGE).await;
    s.answer(MERGE).await;
    assert_eq!(
        (s.on_main("a.txt"), s.on_main("b.txt")),
        ("k".into(), "k".into())
    );
    assert!(s.open_cards().is_empty(), "{:?}", s.open_cards());
}

#[tokio::test]
async fn nothing_is_offered_while_something_above_is_open() {
    let s = Setup::new();
    let top = create(&s.st, json!({"title": "top"}));
    let kid = s.kid(&top, "a.txt").await;
    s.ends(&kid).await;
    assert!(s.asks().is_empty(), "{:?}", s.asks());
    assert!(!s.ship.has_to_go(&kid.id));
}

#[tokio::test]
async fn a_daemon_that_stops_before_the_offer_leaves_it_to_the_next() {
    let s = Setup::new();
    let top = create(&s.st, json!({"title": "top"}));
    let kid = s.kid(&top, "a.txt").await;
    // The first daemon with the mark.
    s.ship.unheard().unwrap();
    s.done_by_hand(&top).await;
    set_intent(&s.st, &kid.id, TaskIntent::Done);

    let next = s.next_daemon();
    let done = next.unheard().unwrap().done;
    assert!(done.contains(&kid.id));
    Arc::clone(&next)
        .finish_shipping(done.into_iter().collect(), Vec::new())
        .await;
    assert_eq!(s.open_cards().len(), 1);
    assert!(next.saved.load().is_empty());
}

/// Exploratory C29 (12/24): the daemon was killed before it merged subtasks that had ended, and the
/// person had ticked the tree off. Nothing merged them later, and no card named them.
#[tokio::test]
async fn subtasks_that_were_not_merged_yet_are_part_of_the_offer() {
    let s = Setup::new();
    let top = create(&s.st, json!({"title": "top"}));
    let mid = create(&s.st, json!({"title": "mid", "parentId": top.id}));
    for t in [&top, &mid] {
        s.wt.ensure(&t.id).await.unwrap();
    }
    let (a, b) = (s.kid(&mid, "a.txt").await, s.kid(&top, "b.txt").await);
    for t in [&a, &mid, &b] {
        set_intent(&s.st, &t.id, TaskIntent::Done);
    }
    s.done_by_hand(&top).await;
    assert_eq!(s.open_cards().len(), 1);
    assert_eq!(s.open_cards()[0].options, [MERGE]);
    s.answer(MERGE).await;
    assert_eq!(
        (s.on_main("a.txt"), s.on_main("b.txt")),
        ("k".into(), "k".into())
    );
    assert!(s.open_cards().is_empty(), "{:?}", s.open_cards());
}
