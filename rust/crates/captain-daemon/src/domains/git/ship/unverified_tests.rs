use captain_core::domains::asks::AnswerParams;
use captain_core::{AskListParams, AskState, TaskIntent};

use super::super::landing::tests::Setup;
use super::*;
use crate::testkit::{set_intent, sh_git};

impl Setup {
    /// As a person does it: no check ran.
    pub(in crate::domains::git::ship) async fn done_by_hand(&self, t: &Task) {
        set_intent(&self.st, &t.id, TaskIntent::Done);
        self.ship.ship(&t.id).await.unwrap();
    }

    pub(in crate::domains::git::ship) fn open_cards(&self) -> Vec<Ask> {
        let p = AskListParams {
            state: Some(AskState::Open),
            ..AskListParams::default()
        };
        self.st.query(|c| c.ask_list(&p)).unwrap().items
    }

    /// Answers the one open card and does what the daemon does on it.
    pub(in crate::domains::git::ship) async fn answer(&self, text: &str) {
        let id = self.open_cards().pop().unwrap().id;
        let p = AnswerParams {
            id: id.clone(),
            text: text.into(),
        };
        self.st
            .command_as("user", |c, ctx| c.ask_answer(ctx, &p))
            .unwrap();
        for task in self.ship.to_retry(&[id]) {
            self.ship.retry(&task).await;
        }
    }
}

#[tokio::test]
async fn work_nobody_checked_is_named_and_lands_only_when_told_to() {
    let s = Setup::new();
    let t = s.work("a", "a.txt", "a\n").await;
    s.done_by_hand(&t).await;
    // A second look (a daemon restart in between) does not ask twice.
    s.ship.ship(&t.id).await.unwrap();
    let cards = s.open_cards();
    assert_eq!(cards.len(), 1);
    let said = format!(
        "\"a\" was marked done without passing verification. Its commits are only on the branch captain/{}, not in main.",
        t.id
    );
    assert!(cards[0].body.ends_with(&said), "{}", cards[0].body);
    assert_eq!(cards[0].options, [MERGE]);
    assert!(!s.ws.join("a.txt").exists());
    s.answer(MERGE).await;
    assert_eq!(s.on_main("a.txt"), "a");
    assert!(s.open_cards().is_empty());
}

#[tokio::test]
async fn an_answer_counts_for_the_work_it_was_given_for() {
    let s = Setup::new();
    let t = s.work("a", "a.txt", "a\n").await;
    s.done_by_hand(&t).await;
    s.answer(MERGE).await;
    s.ship.rt.clock.advance(1_000);
    set_intent(&s.st, &t.id, TaskIntent::Todo);
    let dir = s.wt.ensure(&t.id).await.unwrap().path;
    crate::testkit::commit_file(Path::new(&dir), "b.txt", "b\n");
    s.done_by_hand(&t).await;
    assert!(!s.ws.join("b.txt").exists());
    assert_eq!(s.open_cards().len(), 1);
    // Left as it is: not asked about again.
    s.answer("leave it").await;
    s.ship.ship(&t.id).await.unwrap();
    assert!(!s.ws.join("b.txt").exists());
    assert!(s.open_cards().is_empty());
}

#[tokio::test]
async fn the_card_closes_when_the_task_is_reopened_or_the_work_is_in_main() {
    let s = Setup::new();
    let (a, b) = (
        s.work("a", "a.txt", "a\n").await,
        s.work("b", "b.txt", "b\n").await,
    );
    s.done_by_hand(&a).await;
    s.done_by_hand(&b).await;
    s.ship.close_settled_cards().await.unwrap();
    assert_eq!(s.open_cards().len(), 2);
    set_intent(&s.st, &a.id, TaskIntent::Todo);
    // A squash has the work, not the commits.
    sh_git(&s.ws, &["merge", "--squash", &branch_of(&b.id)]);
    sh_git(&s.ws, &["commit", "-qm", "b by hand"]);
    s.ship.close_settled_cards().await.unwrap();
    assert!(s.open_cards().is_empty(), "{:?}", s.open_cards());
}

#[tokio::test]
async fn nothing_is_said_when_there_is_nothing_to_deliver() {
    let s = Setup::new();
    let none = crate::testkit::create(&s.st, serde_json::json!({"title": "none"}));
    s.wt.ensure(&none.id).await.unwrap();
    s.done_by_hand(&none).await;
    let merged = s.work("m", "m.txt", "m\n").await;
    sh_git(&s.ws, &["merge", "-q", &branch_of(&merged.id)]);
    s.done_by_hand(&merged).await;
    assert!(s.asks().is_empty(), "{:?}", s.asks());
}

#[tokio::test]
async fn work_that_cannot_land_says_so_without_claiming_a_check() {
    let s = Setup::new();
    let t = s.work("a", "a.txt", "a\n").await;
    s.done_by_hand(&t).await;
    std::fs::write(s.ws.join("README.md"), "mine\n").unwrap();
    s.answer(MERGE).await;
    let card = s.open_cards().pop().unwrap();
    assert!(card.body.contains(UNVERIFIED_MARK), "{}", card.body);
    assert!(card.body.contains("has uncommitted changes"));
    sh_git(&s.ws, &["checkout", "-q", "README.md"]);
    s.answer(super::super::retry::RETRY).await;
    assert_eq!(s.on_main("a.txt"), "a");
}

/// A subtask being checked while the person marks its tree done finishes all the same. Its work went
/// into the tree's branch and nobody heard of it (exploratory TQ49, 12/23).
#[tokio::test]
async fn work_merged_into_a_tree_that_is_done_already_is_offered() {
    use crate::domain::Domain;
    use crate::domains::git::integration::MergedLate;
    let s = Setup::new();
    Domain::start(std::sync::Arc::clone(&s.ship)).await.unwrap();
    let t = crate::testkit::create(&s.st, serde_json::json!({"title": "a"}));
    let dir = s.wt.ensure(&t.id).await.unwrap().path;
    s.done_by_hand(&t).await;
    assert!(s.open_cards().is_empty(), "nothing to deliver yet");
    crate::testkit::commit_file(Path::new(&dir), "a.txt", "a\n");
    s.ship.rt.bus.emit(&MergedLate(t.id.clone()));
    for _ in 0..200 {
        if !s.open_cards().is_empty() {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(s.open_cards().len(), 1);
}
