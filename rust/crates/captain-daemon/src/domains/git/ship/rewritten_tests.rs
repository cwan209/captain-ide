use std::path::Path;

use captain_core::{Task, TaskIntent};

use super::super::landing::tests::Setup;
use crate::testkit::{commit_file, set_intent, sh_git};

/// Main ends in a commit the person regrets, and a task was cut from it.
async fn cut_from_a_bad_commit() -> (Setup, Task) {
    let s = Setup::new();
    commit_file(&s.ws, "secret.txt", "s3cret\n");
    let t = s.work("a", "a.txt", "a\n").await;
    (s, t)
}

fn files_on_main(s: &Setup) -> String {
    sh_git(&s.ws, &["ls-tree", "-r", "--name-only", "main"])
}

fn main_tip(s: &Setup) -> String {
    sh_git(&s.ws, &["rev-parse", "main"])
}

/// Runs the command a card ends in, as the person would.
fn run_the_command(card: &str) {
    let command = card.split_once("run: ").unwrap().1;
    let mut sh = std::process::Command::new("sh");
    sh.args(["-c", command]);
    for (k, _) in std::env::vars().filter(|(k, _)| k.starts_with("GIT_")) {
        sh.env_remove(k);
    }
    // The rebase commits, and a CI machine has no name for it.
    for who in ["AUTHOR", "COMMITTER"] {
        sh.env(format!("GIT_{who}_NAME"), "t");
        sh.env(format!("GIT_{who}_EMAIL"), "t@example.com");
    }
    let out = sh.output().unwrap();
    assert!(out.status.success(), "{command}: {out:?}");
}

/// Lands nothing, names the commit, and the command on the card lands only the task's work.
async fn stops_and_the_command_lands_it(s: &Setup, t: &Task) {
    let before = main_tip(s);
    s.pass(t).await;
    assert_eq!(main_tip(s), before);
    let asks = s.asks();
    assert_eq!(asks.len(), 1);
    assert!(asks[0].contains("main was rewritten"), "{}", asks[0]);
    assert!(asks[0].contains("secret.txt\""), "{}", asks[0]);
    run_the_command(&asks[0]);
    let files = files_on_main(s);
    assert!(files.contains("a.txt"), "{files}");
    assert!(!files.contains("secret.txt"), "{files}");
    let log = sh_git(&s.ws, &["log", "--format=%s", "main"]);
    assert!(!log.contains("secret.txt"), "{log}");
    s.ship.close_settled_cards().await.unwrap();
    let rec = s.st.query(|c| c.worktree_for_task(&t.id)).unwrap();
    assert_eq!(rec.unwrap().merged_sha, Some(main_tip(s)));
}

#[tokio::test]
async fn a_commit_amended_away_does_not_come_back() {
    let (s, t) = cut_from_a_bad_commit().await;
    std::fs::write(s.ws.join("good.txt"), "g\n").unwrap();
    sh_git(&s.ws, &["rm", "-q", "secret.txt"]);
    sh_git(&s.ws, &["add", "good.txt"]);
    sh_git(&s.ws, &["commit", "-q", "--amend", "-m", "good"]);
    stops_and_the_command_lands_it(&s, &t).await;
    assert_eq!(s.on_main("good.txt"), "g");
}

#[tokio::test]
async fn a_commit_reset_away_does_not_come_back() {
    let (s, t) = cut_from_a_bad_commit().await;
    sh_git(&s.ws, &["reset", "-q", "--hard", "HEAD~1"]);
    stops_and_the_command_lands_it(&s, &t).await;
}

/// The branch got the commit later than its start, so only main's reflog knows it.
#[tokio::test]
async fn a_commit_the_worker_merged_from_main_does_not_come_back() {
    let s = Setup::new();
    let t = s.work("a", "a.txt", "a\n").await;
    commit_file(&s.ws, "secret.txt", "s3cret\n");
    let w = s.wt.ensure(&t.id).await.unwrap();
    sh_git(Path::new(&w.path), &["merge", "-q", "--no-edit", "main"]);
    sh_git(&s.ws, &["reset", "-q", "--hard", "HEAD~1"]);
    stops_and_the_command_lands_it(&s, &t).await;
}

#[tokio::test]
async fn a_reset_while_the_commands_run_is_noticed_too() {
    let (s, t) = cut_from_a_bad_commit().await;
    commit_file(&s.ws, "later.txt", "l\n");
    let ws = s.ws.display();
    s.verify_with(&format!("git -C {ws} reset -q --hard HEAD~2"));
    s.pass(&t).await;
    assert!(s.asks()[0].contains("main was rewritten"), "{:?}", s.asks());
    assert!(!files_on_main(&s).contains("secret.txt"));
}

/// Exploratory G34: the changes are all still there, so there is nothing to ask.
#[tokio::test]
async fn a_new_message_or_a_rebase_of_the_same_changes_is_no_reason_to_stop() {
    for main_goes_on_in_the_same_file in [false, true] {
        let s = Setup::new();
        let start = main_tip(&s);
        commit_file(&s.ws, "mine.txt", "one\n");
        let old = main_tip(&s);
        let t = s.work("a", "a.txt", "a\n").await;
        // As `git pull --rebase` does: a colleague's commit first, then the same change again.
        sh_git(&s.ws, &["reset", "-q", "--hard", &start]);
        commit_file(&s.ws, "colleague.txt", "c\n");
        sh_git(&s.ws, &["cherry-pick", &old]);
        sh_git(&s.ws, &["commit", "-q", "--amend", "-m", "better words"]);
        if main_goes_on_in_the_same_file {
            commit_file(&s.ws, "mine.txt", "two\n");
        }
        s.pass(&t).await;
        assert!(s.asks().is_empty(), "{:?}", s.asks());
        if main_goes_on_in_the_same_file {
            // A conflict like any other: its worker gets it.
            assert_eq!(s.started().len(), 1);
        } else {
            assert_eq!(s.on_main("a.txt"), "a");
        }
    }
}

/// The same change was made again and then reverted: the merge would bring it back.
#[tokio::test]
async fn a_change_that_main_reverted_since_does_not_come_back() {
    let (s, t) = cut_from_a_bad_commit().await;
    sh_git(&s.ws, &["commit", "-q", "--amend", "-m", "other words"]);
    sh_git(&s.ws, &["revert", "--no-edit", "HEAD"]);
    s.pass(&t).await;
    assert!(s.asks()[0].contains("main was rewritten"), "{:?}", s.asks());
    assert!(!files_on_main(&s).contains("secret.txt"));
}

/// Undoing a landing takes the task's own commits off main; it may land again.
/// `--hard`, as `--keep` takes a file for changed when only its times differ from the index.
#[tokio::test]
async fn a_task_whose_landing_was_undone_lands_again() {
    let s = Setup::new();
    let start = main_tip(&s);
    let t = s.work("a", "a.txt", "a\n").await;
    let w = s.wt.ensure(&t.id).await.unwrap();
    for file in ["b.txt", "c.txt", "d.txt"] {
        s.pass(&t).await;
        assert_eq!(s.on_main("a.txt"), "a");
        sh_git(&s.ws, &["reset", "-q", "--hard", &start]);
        set_intent(&s.st, &t.id, TaskIntent::Todo);
        commit_file(Path::new(&w.path), file, "more\n");
    }
    // Merged and undone by hand.
    sh_git(&s.ws, &["merge", "-q", &format!("captain/{}", t.id)]);
    sh_git(&s.ws, &["reset", "-q", "--hard", &start]);
    commit_file(Path::new(&w.path), "e.txt", "more\n");
    s.pass(&t).await;
    assert!(s.asks().is_empty(), "{:?}", s.asks());
    assert_eq!(s.on_main("e.txt"), "more");
}
