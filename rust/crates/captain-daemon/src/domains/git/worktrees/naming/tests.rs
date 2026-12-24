use captain_core::TaskIntent;
use serde_json::json;

use super::*;
use crate::domains::git::worktrees::tests::{Fx, fx};
use crate::testkit::{commit_file, create, set_intent, sh_git};

fn end(t: &Task) -> &str {
    &t.id[30..]
}

async fn made(f: &Fx, v: serde_json::Value) -> (Task, String) {
    let t = create(&f.store, v);
    let w = f.wt.ensure(&t.id).await.unwrap();
    assert_eq!(f.wt.branch_of(&t.id), w.branch);
    (t, w.branch)
}

#[test]
fn a_title_is_spelled_for_a_branch() {
    for (title, said) in [
        ("Latency report", "latency-report"),
        (
            "  Fix: `foo_bar`/baz.. ~^:?*[\\ @{x}.lock ",
            "fix-foo-bar-baz-x-lock",
        ),
        ("Don't retry; try/catch", "dont-retry-catch"),
        ("修复 login 超时", "login"),
        ("修复登录", ""),
        ("🚀🚀", ""),
        (
            "one two three four five six seven eight nine ten",
            "one-two-three-four-five-six-seven-eight",
        ),
        (&"x".repeat(300), &"x".repeat(MAX_WORDS)),
    ] {
        assert_eq!(words(title, false), said, "{title}");
    }
    assert_eq!(words("修复 login 超时！", true), "修复-login-超时");
}

#[test]
fn a_ticket_is_told_from_what_only_looks_like_one() {
    assert_eq!(
        tickets_in("ABC-123修复, see AB2-9 and ABC-123"),
        ["ABC-123", "AB2-9"]
    );
    for none in [
        "UTF-8 and SHA-256",
        "CVE-2024-1234",
        "x-ABC-1",
        "abc-12",
        "A-1",
        "ABC-12x",
        "ABC-0",
    ] {
        assert!(tickets_in(none).is_empty(), "{none}");
    }
}

#[tokio::test]
async fn a_branch_says_ticket_and_title_and_keeps_its_name() {
    let f = fx();
    let (t, branch) = made(&f, json!({"title": "ABC-123: Latency report"})).await;
    assert_eq!(branch, format!("quoll/ABC-123-latency-report-{}", end(&t)));
    let sub = json!({"title": "Add p99", "brief": "Like XY-7, for ABC-123.", "parentId": t.id});
    let (part, sub) = made(&f, sub).await;
    assert_eq!(sub, format!("quoll/ABC-123-add-p99-{}", end(&part)));
    let (tidy, briefed) = made(
        &f,
        json!({"title": "Tidy up", "brief": "Do XY-7, only XY-7"}),
    )
    .await;
    assert_eq!(briefed, format!("quoll/XY-7-tidy-up-{}", end(&tidy)));
    let (rocket, bare) = made(&f, json!({"title": "🚀"})).await;
    assert_eq!(
        bare,
        format!("quoll/task-{}", &rocket.id[rocket.id.len() - 8..])
    );

    for name in [&branch, &sub, &briefed, &bare] {
        assert!(is_task_branch(name));
        let known = f.store.query(|c| c.task_of_branch(name)).unwrap();
        assert!(known.is_some(), "{name}");
    }
    // Renamed, then archived and taken up again: the branch is the one it was.
    f.store
        .command_as("user", |c, ctx| {
            let p = serde_json::from_value(json!({
                "id": t.id, "expectVersion": t.version, "patch": {"title": "Another"}
            }));
            c.task_update(ctx, &p.unwrap())
        })
        .unwrap();
    let state = f.wt.inspect(&t.id).await.unwrap();
    f.wt.remove_subtree(&state).await.unwrap();
    assert_eq!(f.wt.ensure(&t.id).await.unwrap().branch, branch);
}

#[tokio::test]
async fn chinese_stays_where_the_repository_does_not_speak_against_it() {
    let f = fx();
    let title = "修复 login 超时";
    let (t, branch) = made(&f, json!({"title": title})).await;
    assert_eq!(branch, format!("quoll/修复-login-超时-{}", end(&t)));
    for n in 0..5 {
        commit_file(f.wt.workspace(), &format!("{n}.txt"), "x\n");
    }
    let (t, branch) = made(&f, json!({"title": title})).await;
    assert_eq!(branch, format!("quoll/login-{}", end(&t)));
}

/// Made before names were readable, with and without a record of it.
#[tokio::test]
async fn an_old_branch_keeps_its_name() {
    let f = fx();
    let t = create(&f.store, json!({"title": "Old one"}));
    let old = by_id(&t.id);
    sh_git(f.wt.workspace(), &["branch", &old]);
    assert_eq!(f.wt.ensure(&t.id).await.unwrap().branch, old);
    set_intent(&f.store, &t.id, TaskIntent::Done);
    assert_eq!(f.wt.branch_of(&t.id), old);
}

#[tokio::test]
async fn a_name_another_task_has_gets_more_digits() {
    let f = fx();
    let (a, b) = (
        create(&f.store, json!({"title": "Same"})),
        create(&f.store, json!({"title": "Same"})),
    );
    let first = f.wt.branch_for(&b.id, f.wt.workspace()).await.unwrap();
    let p = captain_core::RecordWorktreeParams {
        task_id: a.id.clone(),
        repo: "/other".into(),
        path: "/other/w".into(),
        branch: first.clone(),
        base_sha: "0".into(),
    };
    f.store
        .command_as("system", |c, ctx| c.worktree_record(ctx, &p))
        .unwrap();
    let second = f.wt.branch_for(&b.id, f.wt.workspace()).await.unwrap();
    assert_ne!(first, second);
    assert_eq!(second, format!("quoll/same-{}", &b.id[b.id.len() - 8..]));
}

/// The checked commit's ref goes with the branch of a deleted task, and only then.
#[tokio::test]
async fn deleting_a_branch_forgets_what_was_checked_of_a_task_that_is_gone() {
    let f = fx();
    let ws = f.wt.workspace();
    let (t, branch) = made(&f, json!({"title": "Kept"})).await;
    f.wt.pin_checked(ws, &t.id).await.unwrap();
    let gone = "refs/captain/checked/t_00000000000000000000000000001234";
    sh_git(ws, &["update-ref", gone, "HEAD"]);
    sh_git(ws, &["branch", "captain/gone-1234"]);
    let refs = || sh_git(ws, &["for-each-ref", "--format=%(refname)", CHECKED_REFS]);
    f.wt.delete_branch("captain/gone-1234").await.unwrap();
    assert_eq!(refs(), format!("{CHECKED_REFS}/{}", t.id));
    f.wt.drop_checked_of_gone(ws, &branch).await;
    assert_eq!(refs(), format!("{CHECKED_REFS}/{}", t.id));
}

const CHECKED_REFS: &str = "refs/captain/checked";

/// Branches from before the product was renamed are still ours.
#[test]
fn both_prefixes_are_recognised() {
    for ours in ["quoll/abc-1234", "captain/abc-1234", "captain/t_01abc"] {
        assert!(is_task_branch(ours), "{ours}");
    }
    for not in ["quoll/", "quolls/x", "feature/quoll/x", "quoll/t_1-try-2"] {
        assert!(!is_task_branch(not), "{not}");
    }
    assert!(may_be_of("captain/same-1234", "t_ab1234"));
}
