use std::path::Path;

use serde_json::json;

use super::landing::tests::Setup;
use super::pr_text::{Commit, changes, parse, title};
use super::units::Base;
use crate::domains::git::worktrees::branch_of;
use crate::testkit::{create, sh_git};

fn commit(subject: &str, body: &str) -> Commit {
    Commit {
        subject: subject.into(),
        body: body.into(),
    }
}

#[test]
fn a_commit_keeps_its_text_and_loses_its_trailers() {
    let log = "fix: count from the due date\u{1f}It counted from the invoice date.\n\n\
               Refs: #4\n\nCo-Authored-By: Claude <a@b.c>\n\u{1e}\ntest: cover it\u{1f}\u{1e}\n";
    assert_eq!(
        parse(log),
        [
            commit(
                "fix: count from the due date",
                "It counted from the invoice date.\n\nRefs: #4"
            ),
            commit("test: cover it", ""),
        ]
    );
    assert_eq!(parse(""), []);
}

#[test]
fn one_commit_gives_its_body_and_several_a_list() {
    assert_eq!(changes(&[]), None);
    let one = [commit("fix: a", "Because of b.")];
    assert_eq!(changes(&one).as_deref(), Some("Because of b."));
    let bare = [commit("fix: a", "")];
    assert_eq!(changes(&bare).as_deref(), Some("- fix: a"));
    let two = [commit("fix: a", "x"), commit("test: a", "")];
    assert_eq!(changes(&two).as_deref(), Some("- fix: a\n- test: a"));
    let many = vec![commit("fix: a", ""); 32];
    let text = changes(&many).unwrap();
    assert!(text.ends_with("- … and 2 more commits"), "{text}");
}

#[tokio::test]
async fn the_pr_says_what_changed_not_what_the_worker_was_told() {
    let s = Setup::new();
    let t = create(
        &s.st,
        json!({"title": "修复逾期判断", "brief": "不要复制一份", "acceptance": "逾期从到期日算"}),
    );
    let w = s.wt.ensure(&t.id).await.unwrap();
    let dir = Path::new(&w.path);
    std::fs::write(dir.join("due.txt"), "x\n").unwrap();
    sh_git(dir, &["add", "due.txt"]);
    let message = "fix: count overdue from the due date\n\nIt counted from the invoice date.";
    sh_git(dir, &["commit", "-qm", message]);
    let base = Base {
        branch: "main".into(),
        ..Base::default()
    };
    let text = s
        .ship
        .pr_text(&t, &s.ws, &branch_of(&t.id), &base)
        .await
        .unwrap();
    assert_eq!(text.title, "fix: count overdue from the due date");
    assert!(
        text.body
            .starts_with("## What changed\n\nIt counted from the invoice date.\n\n"),
        "{}",
        text.body
    );
    assert!(!text.body.contains("不要复制一份"), "{}", text.body);
    assert!(text.body.contains("逾期从到期日算"), "{}", text.body);
}

#[test]
fn a_tree_of_several_commits_goes_by_its_own_title() {
    let s = Setup::new();
    let t = create(&s.st, json!({"title": "Waiting list"}));
    let two = [commit("feat: queue", ""), commit("feat: page", "")];
    assert_eq!(title(&t, &two, true), "Waiting list");
    assert_eq!(title(&t, &two[..1], true), "feat: queue");
    // Of one task: the change first, then what corrects it.
    assert_eq!(title(&t, &two, false), "feat: queue");
    assert_eq!(title(&t, &[], false), "Waiting list");
}
