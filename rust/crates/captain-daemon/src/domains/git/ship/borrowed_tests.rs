use std::path::Path;

use captain_core::domains::tasks::MoveParams;
use captain_core::{Task, TaskIntent};
use serde_json::json;

use super::super::landing::tests::Setup;
use crate::testkit::{commit_file, create, set_intent, sh_git};

/// A finished subtask of `parent` with one commit, merged into its branch.
async fn part(s: &Setup, parent: &Task, title: &str) -> Task {
    let kid = create(&s.st, json!({"title": title, "parentId": parent.id}));
    let w = s.wt.ensure(&kid.id).await.unwrap();
    commit_file(Path::new(&w.path), &format!("{title}.txt"), "x\n");
    set_intent(&s.st, &kid.id, TaskIntent::Done);
    s.wt.integrate(&parent.id).await.unwrap();
    kid
}

fn moved(s: &Setup, kid: &Task, to: &Task) {
    let version = s.ship.current(kid).unwrap().version;
    let p: MoveParams = serde_json::from_value(
        json!({"id": kid.id, "expectVersion": version, "newParentId": to.id}),
    )
    .unwrap();
    s.st.command_as("user", |c, ctx| c.task_move(ctx, &p))
        .unwrap();
}

fn files_on_main(s: &Setup) -> String {
    sh_git(&s.ws, &["ls-tree", "-r", "--name-only", "main"])
}

/// "second" was cut from a branch that had "first", and goes to the tree "new".
async fn second_moved_to_a_new_tree(s: &Setup) -> (Task, Task, Task) {
    let old = create(&s.st, json!({"title": "old"}));
    let new = create(&s.st, json!({"title": "new"}));
    part(s, &old, "first").await;
    let second = part(s, &old, "second").await;
    moved(s, &second, &new);
    s.wt.integrate(&new.id).await.unwrap();
    (old, new, second)
}

#[tokio::test]
async fn work_of_an_unfinished_tree_is_not_landed_by_another() {
    let s = Setup::new();
    let (old, new, _) = second_moved_to_a_new_tree(&s).await;
    let before = files_on_main(&s);
    s.pass(&new).await;
    assert_eq!(files_on_main(&s), before);
    let asks = s.asks();
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert!(
        asks[0].contains("too: \"old\" › \"first\". Nothing is lost"),
        "{}",
        asks[0]
    );
    let branch = s.wt.branch_of(&new.id);
    let pr = s.ship.borrowed_in_pr(&new, &s.ws, &branch, "main");
    let pr = pr.await.unwrap();
    assert!(
        pr.contains("when it was opened: \"old\" › \"first\"."),
        "{pr}"
    );
    // Once that tree is finished, there is nothing to hold back.
    s.pass(&old).await;
    s.ship.retry(&new.id).await;
    let files = files_on_main(&s);
    assert!(files.contains("first.txt") && files.contains("second.txt"));
    assert_eq!(s.asks().len(), 1);
}

/// Its own PR said nothing about the work it brought along (exploratory TQ83, 12/24).
#[tokio::test]
async fn the_pr_of_a_moved_subtask_names_the_work_it_was_built_on() {
    let s = Setup::new();
    let (_, _, second) = second_moved_to_a_new_tree(&s).await;
    let branch = s.wt.branch_of(&second.id);
    let second = s.ship.current(&second).unwrap();
    let pr = s.ship.borrowed_in_pr(&second, &s.ws, &branch, "main");
    let pr = pr.await.unwrap();
    assert!(
        pr.contains("\"old\" › \"first\". It was moved from there"),
        "{pr}"
    );
}

/// Its PR shows the other part's work too, and is not to be merged before that one's.
#[tokio::test]
async fn a_part_that_holds_another_without_waiting_for_it_names_it() {
    let s = Setup::new();
    let root = create(&s.st, json!({"title": "root", "prPerSubtask": true}));
    let sub = |title: &str| create(&s.st, json!({"title": title, "parentId": root.id}));
    let (a, b) = (sub("a"), sub("b"));
    let wa = s.wt.ensure(&a.id).await.unwrap();
    commit_file(Path::new(&wa.path), "a.txt", "x\n");
    let wb = s.wt.ensure(&b.id).await.unwrap();
    let dir = Path::new(&wb.path);
    sh_git(dir, &["merge", "-q", &s.wt.branch_of(&a.id)]);
    commit_file(dir, "b.txt", "x\n");
    let held = async |t: &Task, base: &str| {
        let branch = s.wt.branch_of(&t.id);
        let found = s.ship.of_trees(t, &s.ws, &branch, base, true).await;
        let found = found.unwrap();
        found.into_iter().map(|(t, _)| t.id).collect::<Vec<_>>()
    };
    assert_eq!(
        held(&b, "refs/heads/main").await,
        std::slice::from_ref(&a.id)
    );
    assert!(held(&a, "refs/heads/main").await.is_empty());
    let on_a = format!("refs/heads/{}", s.wt.branch_of(&a.id));
    assert!(held(&b, &on_a).await.is_empty());
}

/// The other task went on after "second" was cut from its branch.
#[tokio::test]
async fn work_begun_in_a_branch_that_went_on_is_still_that_of_its_tree() {
    let s = Setup::new();
    let old = create(&s.st, json!({"title": "old"}));
    let first = create(&s.st, json!({"title": "first", "parentId": old.id}));
    let w = s.wt.ensure(&first.id).await.unwrap();
    commit_file(Path::new(&w.path), "first.txt", "x\n");
    let second = create(&s.st, json!({"title": "second", "parentId": first.id}));
    let kid = s.wt.ensure(&second.id).await.unwrap();
    commit_file(Path::new(&kid.path), "second.txt", "x\n");
    commit_file(Path::new(&w.path), "more.txt", "x\n");
    set_intent(&s.st, &second.id, TaskIntent::Done);
    let new = create(&s.st, json!({"title": "new"}));
    moved(&s, &second, &new);
    s.wt.integrate(&new.id).await.unwrap();
    s.pass(&new).await;
    let asks = s.asks();
    assert_eq!(asks.len(), 1, "{asks:?}");
    assert!(asks[0].contains("too: \"old\" › \"first\"."), "{}", asks[0]);
}

#[tokio::test]
async fn a_pr_is_not_named_after_the_work_it_started_from() {
    let s = Setup::new();
    let old = create(&s.st, json!({"title": "old"}));
    let w = s.wt.ensure(&old.id).await.unwrap();
    commit_file(Path::new(&w.path), "old.txt", "x\n");
    let new = create(&s.st, json!({"title": "new"}));
    let w = s.wt.ensure(&new.id).await.unwrap();
    sh_git(
        Path::new(&w.path),
        &["merge", "-q", "--ff-only", &s.wt.branch_of(&old.id)],
    );
    commit_file(Path::new(&w.path), "new.txt", "x\n");
    let subjects = async |t: &Task| {
        let branch = s.wt.branch_of(&t.id);
        let commits = s.ship.commits(t, &s.ws, &branch, "main").await.unwrap();
        commits.into_iter().map(|c| c.subject).collect::<Vec<_>>()
    };
    assert_eq!(subjects(&new).await, ["edit new.txt"]);
    assert_eq!(subjects(&old).await, ["edit old.txt"]);
}

#[tokio::test]
async fn a_subtask_that_was_merged_here_and_then_moved_away_holds_nothing_back() {
    let s = Setup::new();
    let (old, _, _) = second_moved_to_a_new_tree(&s).await;
    s.pass(&old).await;
    assert!(files_on_main(&s).contains("first.txt"));
    assert_eq!(s.asks(), Vec::<String>::new());
}

#[tokio::test]
async fn nobody_waits_for_a_cancelled_tree() {
    let s = Setup::new();
    let (old, new, _) = second_moved_to_a_new_tree(&s).await;
    set_intent(&s.st, &old.id, TaskIntent::Cancelled);
    s.pass(&new).await;
    let asks = s.asks();
    assert_eq!(asks.len(), 1, "{asks:?}");
    let says = |what: &str| asks[0].contains(what);
    assert!(says("That tree was cancelled, so") && !says("To wait"));
}
