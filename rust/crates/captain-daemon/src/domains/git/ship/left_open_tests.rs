use std::path::Path;

use captain_core::{Task, TaskIntent};
use serde_json::json;

use super::super::landing::tests::Setup;
use super::super::unverified::MERGE;
use crate::testkit::{commit_file, create, set_intent};

async fn part(s: &Setup, parent: &Task, title: &str, file: Option<&str>) -> Task {
    let t = create(&s.st, json!({"title": title, "parentId": parent.id}));
    let w = s.wt.ensure(&t.id).await.unwrap();
    if let Some(file) = file {
        commit_file(Path::new(&w.path), file, "x\n");
    }
    t
}

#[tokio::test]
async fn unfinished_subtasks_are_named_on_the_card_that_offers_the_rest() {
    let s = Setup::new();
    let top = s.work("top", "top.txt", "x\n").await;
    let half = part(&s, &top, "half", Some("half.txt")).await;
    part(&s, &top, "empty", None).await;
    s.done_by_hand(&top).await;
    s.ship.ship(&top.id).await.unwrap();
    let cards = s.open_cards();
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert_eq!(cards[0].options, [MERGE]);
    let named = format!(
        "not in main. Unfinished subtasks keep their commits on their own branches: \"half\" ({})",
        s.wt.branch_of(&half.id)
    );
    assert!(cards[0].body.ends_with(&named), "{}", cards[0].body);
    s.answer(MERGE).await;
    assert_eq!(s.on_main("top.txt"), "x");
    assert!(!s.ws.join("half.txt").exists());
}

/// The card went on naming work that its button delivers by now (exploratory test 12/23).
#[tokio::test]
async fn the_card_is_replaced_when_what_it_names_changes() {
    for offers in [true, false] {
        let s = Setup::new();
        let top = create(&s.st, json!({"title": "top"}));
        let dir = s.wt.ensure(&top.id).await.unwrap().path;
        if offers {
            commit_file(Path::new(&dir), "top.txt", "x\n");
        }
        let a = part(&s, &top, "first", Some("a.txt")).await;
        let b = part(&s, &top, "second", Some("b.txt")).await;
        s.done_by_hand(&top).await;
        let old = s.open_cards().remove(0);
        let (one, two) = (s.wt.branch_of(&a.id), s.wt.branch_of(&b.id));
        assert!(old.body.contains(&one) && old.body.contains(&two));
        s.ship.close_settled_cards().await.unwrap();
        assert_eq!(s.open_cards()[0].id, old.id, "nothing changed");

        set_intent(&s.st, &a.id, TaskIntent::Cancelled);
        s.ship.close_settled_cards().await.unwrap();
        let cards = s.open_cards();
        assert_eq!(cards.len(), 1, "{cards:?}");
        assert!(!cards[0].body.contains(&one) && cards[0].body.contains(&two));
        assert_eq!(cards[0].options, old.options);
        set_intent(&s.st, &b.id, TaskIntent::Cancelled);
        s.ship.close_settled_cards().await.unwrap();
        let cards = s.open_cards();
        assert_eq!(cards.len(), usize::from(offers), "{cards:?}");
        if offers {
            assert!(cards[0].body.ends_with("not in main."), "{}", cards[0].body);
            s.answer(MERGE).await;
            assert_eq!(s.on_main("top.txt"), "x");
        }
    }
}

#[tokio::test]
async fn alone_they_get_one_card_until_there_is_something_to_offer() {
    let s = Setup::new();
    let top = create(&s.st, json!({"title": "top"}));
    s.wt.ensure(&top.id).await.unwrap();
    let half = part(&s, &top, "half", Some("half.txt")).await;
    let last = part(&s, &top, "last", Some("last.txt")).await;
    set_intent(&s.st, &last.id, TaskIntent::Cancelled);
    s.done_by_hand(&top).await;
    s.ship.ship(&top.id).await.unwrap();
    let cards = s.open_cards();
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert!(super::is_card(&cards[0]) && cards[0].options.is_empty());
    assert!(
        !cards[0].body.contains("last"),
        "given up: {}",
        cards[0].body
    );
    s.ship.close_settled_cards().await.unwrap();
    assert_eq!(s.open_cards().len(), 1);

    // Work that comes into the tree after all: still one card.
    let dir = s.wt.ensure(&top.id).await.unwrap().path;
    commit_file(Path::new(&dir), "top.txt", "x\n");
    s.ship.ship(&top.id).await.unwrap();
    let cards = s.open_cards();
    assert_eq!(cards.len(), 1, "{cards:?}");
    assert!(cards[0].body.contains(&s.wt.branch_of(&half.id)) && !super::is_card(&cards[0]));
}

#[tokio::test]
async fn the_card_goes_when_the_tree_goes_on_or_nothing_is_left() {
    for reopened in [true, false] {
        let s = Setup::new();
        let top = create(&s.st, json!({"title": "top"}));
        s.wt.ensure(&top.id).await.unwrap();
        let half = part(&s, &top, "half", Some("half.txt")).await;
        s.done_by_hand(&top).await;
        assert_eq!(s.open_cards().len(), 1);
        if reopened {
            set_intent(&s.st, &top.id, TaskIntent::Todo);
        } else {
            set_intent(&s.st, &half.id, TaskIntent::Cancelled);
        }
        s.ship.close_settled_cards().await.unwrap();
        assert!(s.open_cards().is_empty(), "{reopened}");
    }
}
