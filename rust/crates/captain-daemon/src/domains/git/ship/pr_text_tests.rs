use std::path::Path;

use captain_core::domains::tasks::AddDepParams;
use serde_json::json;

use super::again::Pr;
use super::landing::tests::Setup;
use super::pr_text::{Commit, changes, for_reviewers, parse, title};
use super::units::Base;
use crate::testkit::{commit_file, create, sh_git};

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
    let two = [commit("fix: a", ""), commit("test: a", "")];
    assert_eq!(changes(&two).as_deref(), Some("- fix: a\n- test: a"));
    // A correction leaves what the first commit said.
    let mended = [
        commit("fix: a", "Because of b.\n\n    code"),
        commit("test: a", ""),
        commit("fix: c", "It was d."),
    ];
    assert_eq!(
        changes(&mended).as_deref(),
        Some(
            "- fix: a\n\n  Because of b.\n\n      code\n\nLater commits, oldest first. Where one says something else than the text above it, the later one holds:\n\n- test: a\n- fix: c\n\n  It was d."
        )
    );
    let mut long = vec![commit("fix: a", "x"); 6];
    long[0].body = "Because of b.".into();
    let text = changes(&long).unwrap();
    assert!(text.starts_with("- fix: a\n\n  Because of b.\n\nLater commits"));
    assert!(text.contains("holds:\n\n- fix: a\n- fix: a"), "{text}");
    assert!(!text.contains("  x"), "{text}");
    let many = vec![commit("fix: a", ""); 32];
    let text = changes(&many).unwrap();
    assert!(text.ends_with("- … and 2 more commits"), "{text}");
}

#[test]
fn a_reviewer_does_not_read_about_lessons() {
    let mixed = "all 2 criteria hold\n\nDetails: Lesson 1, Ports: does not apply, no server\n\
                 - Lesson 2, Dates: followed\n**Decision 1**: kept, sorted\nDecision 2: not touched\nran `make test`\nLessons learned: none";
    assert_eq!(
        for_reviewers(mixed),
        "all 2 criteria hold\n\nDetails:\nran `make test`\nLessons learned: none"
    );
    let on = "Ran `make test`, see Decision 3 of the plan. Decision 1: kept, sorted. Decision 2: not touched";
    assert_eq!(
        for_reviewers(on),
        "Ran `make test`, see Decision 3 of the plan."
    );
    // The words that lead to them go too.
    for led in [
        "两条都满足。\n\n决定核对：\n- Decision 1: kept\n- Decision 2: not touched",
        "两条都满足。决定核对：Decision 1: not touched，没有改接口",
        "两条都满足。\n## 决定\nDecision 1: kept",
    ] {
        assert_eq!(for_reviewers(led), "两条都满足。");
    }
    let only = "all 2 criteria hold\n\nDetails:\nLesson 1, Ports: does not apply";
    assert_eq!(for_reviewers(only), "all 2 criteria hold");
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
        .pr_text(&t, &s.ws, &s.wt.branch_of(&t.id), &base)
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

/// Real use, 12/23: three PRs of one tree had the first one's title.
#[tokio::test]
async fn a_subtasks_pr_leaves_out_the_one_it_builds_on() {
    let s = Setup::new();
    let root = create(&s.st, json!({"title": "root", "prPerSubtask": true}));
    let sub = |title: &str| create(&s.st, json!({"title": title, "parentId": root.id}));
    let (a, b) = (sub("a"), sub("b"));
    let dep = AddDepParams {
        blocker_id: a.id.clone(),
        blocked_id: b.id.clone(),
    };
    s.st.command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
        .unwrap();
    let commit = |dir: &Path, file: &str, message: &str| {
        std::fs::write(dir.join(file), "x\n").unwrap();
        sh_git(dir, &["add", file]);
        sh_git(dir, &["commit", "-qm", message]);
    };
    let wa = s.wt.ensure(&a.id).await.unwrap();
    commit(Path::new(&wa.path), "a.txt", "feat: queue");
    let wb = s.wt.ensure(&b.id).await.unwrap();
    let dir = Path::new(&wb.path);
    sh_git(dir, &["merge", "-q", &s.wt.branch_of(&a.id)]);
    commit(dir, "b.txt", "feat: tell the next in line");
    // Squashed into main, a's own commit is still in b's branch and not in main.
    sh_git(&s.ws, &["merge", "-q", "--squash", &s.wt.branch_of(&a.id)]);
    sh_git(&s.ws, &["commit", "-qm", "feat: queue (#1)"]);
    let base = Base {
        branch: "main".into(),
        ..Base::default()
    };
    let text = s
        .ship
        .pr_text(&b, &s.ws, &s.wt.branch_of(&b.id), &base)
        .await
        .unwrap();
    assert_eq!(text.title, "feat: tell the next in line");
    assert!(!text.body.contains("queue"), "{}", text.body);
}

/// Real Claude, 12/24: a part added later, from the work of the others, had the title of the first.
#[tokio::test]
async fn a_part_that_holds_another_without_waiting_for_it_has_its_own_title() {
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
    let base = Base {
        branch: "main".into(),
        ..Base::default()
    };
    for (t, own) in [(&b, "b.txt"), (&a, "a.txt")] {
        let branch = s.wt.branch_of(&t.id);
        let text = s.ship.pr_text(t, &s.ws, &branch, &base).await.unwrap();
        assert!(text.title.contains(own), "{}", text.title);
    }
}

/// Real Claude, 12/25: #10 on top of #9 had main merged in, and for a while the title of #4.
#[tokio::test]
async fn a_stacked_pr_leaves_out_what_others_brought_to_main() {
    let s = Setup::new();
    let root = create(&s.st, json!({"title": "root", "prPerSubtask": true}));
    let sub = |title: &str| create(&s.st, json!({"title": title, "parentId": root.id}));
    let (a, b) = (sub("a"), sub("b"));
    let dep = AddDepParams {
        blocker_id: a.id.clone(),
        blocked_id: b.id.clone(),
    };
    s.st.command_as("user", |c, ctx| c.task_add_dep(ctx, &dep))
        .unwrap();
    let wa = s.wt.ensure(&a.id).await.unwrap();
    commit_file(Path::new(&wa.path), "a.txt", "x\n");
    commit_file(&s.ws, "others.txt", "x\n");
    let wb = s.wt.ensure(&b.id).await.unwrap();
    let dir = Path::new(&wb.path);
    sh_git(dir, &["merge", "-q", "--no-edit", "main"]);
    commit_file(dir, "b.txt", "x\n");
    let base = Base {
        branch: s.wt.branch_of(&a.id),
        ..Base::default()
    };
    let branch = s.wt.branch_of(&b.id);
    let text = s.ship.pr_text(&b, &s.ws, &branch, &base).await.unwrap();
    assert!(text.title.contains("b.txt"), "{}", text.title);
    assert!(!text.body.contains("others.txt"), "{}", text.body);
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
    let zh = captain_core::Task {
        title: "候补名单".into(),
        ..t.clone()
    };
    assert_eq!(title(&zh, &two, true), "feat: queue (and 1 more)");
    let told = |brief: &str| {
        let t = captain_core::Task {
            brief: brief.into(),
            ..zh.clone()
        };
        title(&t, &two, true)
    };
    assert_eq!(
        told("客满时可以排队。\n\nPR title: feat: a waiting list for full days"),
        "feat: a waiting list for full days"
    );
    assert_eq!(told("PR title: 候补名单"), "feat: queue (and 1 more)");
    // Not the first one when that only led up to it.
    let looks = commit("docs: two looks to choose from", "");
    let fix = commit("fix(ui): wrap", "");
    let led = [looks.clone(), fix.clone(), two[0].clone()];
    assert_eq!(title(&zh, &led, true), "feat: queue (and 2 more)");
    assert_eq!(title(&zh, &led[..2], true), "fix(ui): wrap (and 1 more)");
    let plain = [looks, commit("fixtures for the page", "")];
    let first = "docs: two looks to choose from (and 1 more)";
    assert_eq!(title(&zh, &plain, true), first);
    let mut own = two.clone();
    own[1].subject = "feat: 候补通知".into();
    assert_eq!(title(&zh, &own, true), "候补名单");
}

/// Real Claude, 12/23: the PR that brought a reverted feature back told of its last fix only. The
/// agent may also have merged the revert and left the feature out.
#[tokio::test]
async fn reverted_work_is_told_again_only_where_it_is_back() {
    let s = Setup::new();
    let t = s.work("ship", "ship.txt", "cost\nfree\n").await;
    let branch = s.wt.branch_of(&t.id);
    let head = sh_git(&s.ws, &["rev-parse", &branch]);
    sh_git(&s.ws, &["merge", "-q", "--squash", &branch]);
    sh_git(&s.ws, &["commit", "-qm", "ship (#1)"]);
    let merge = sh_git(&s.ws, &["rev-parse", "HEAD"]);
    let pr: Pr = serde_json::from_value(json!({
        "number": 1, "url": "u", "state": "MERGED", "headRefOid": head,
        "baseRefName": "main", "mergeCommit": {"oid": merge},
    }))
    .unwrap();
    let origin = "refs/remotes/origin/main";
    let back = async || s.ship.back_again(&s.ws, &branch, "main", &pr).await;
    sh_git(&s.ws, &["update-ref", origin, "main"]);
    assert_eq!(back().await, None, "nobody reverted it");

    sh_git(&s.ws, &["revert", "--no-edit", "HEAD"]);
    sh_git(&s.ws, &["update-ref", origin, "main"]);
    let dir = s.wt.ensure(&t.id).await.unwrap().path;
    let dir = Path::new(&dir);
    let all = Some([head.clone(), format!("^{merge}^1")]);
    assert_eq!(back().await, all, "still in the branch");
    sh_git(dir, &["merge", "-q", "--no-edit", "-s", "ours", "main"]);
    commit_file(dir, "ship.txt", "cost\nfree from 50\n");
    assert_eq!(back().await, all, "worked on since");

    sh_git(dir, &["rm", "-q", "ship.txt"]);
    sh_git(dir, &["commit", "-qm", "leave it out"]);
    assert_eq!(back().await, None, "left out");
}
