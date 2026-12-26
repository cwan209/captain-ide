//! News that reached no agent.

use std::path::Path;

use captain_core::TaskIntent;

use super::*;
use crate::testkit::{RunCall, commit_file, init_repo, set_intent, sh_git};

fn ended(h: &H, id: String) {
    let p = captain_core::domains::runs::TransitionParams {
        id,
        to: captain_core::RunState::Exited,
        confidence: captain_core::Confidence::Certain,
        signal: None,
        exit_code: Some(Some(0)),
    };
    h.store
        .command_as("system", |c, ctx| c.run_transition(ctx, &p))
        .unwrap();
}

/// Its worker handed the task over and ended before it heard that CI failed on `sha`.
async fn failed(h: &H, task: &Task, sha: &str) {
    let worker = live_run(&h.store, Some(&task.id), RunRole::Worker);
    let head = format!("captain/{}", task.id);
    let summary = format!("CI failed on {sha}");
    let key = format!("ci_failed@{sha}");
    // The worker is told a moment later, all news at once. On a busy machine that moment was over
    // before it had ended here: it heard, and rightly no card came.
    tokio::time::pause();
    let said = change("pr.ci_failed", &key, &summary, json!({"headRef": head}));
    h.observe(
        &[("acme/app#12", json!({"state": "OPEN", "comments": []}))],
        &[("acme/app#12", said)],
    );
    settle().await;
    set_intent(&h.store, &task.id, TaskIntent::Done);
    ended(h, worker.id);
    tokio::time::resume();
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        wait().await;
    }
}

/// What the person sees of it, without what shipping asks about the finished task.
fn cards(h: &H) -> Vec<String> {
    let all = h.open_asks().into_iter().map(|a| a.body);
    all.filter(|b| b.contains("CI failed")).collect()
}

#[tokio::test]
async fn the_person_reads_news_and_no_orders_and_nothing_about_an_older_commit() {
    let h = H::new().await;
    let ws = h.dir.path().join("ws");
    init_repo(&ws);
    let task = create(
        &h.store,
        json!({"title": "Login", "repo": ws.to_str().unwrap()}),
    );
    let w = h.worktrees.ensure(&task.id).await.unwrap();
    let dir = Path::new(&w.path);
    commit_file(dir, "a.txt", "one\n");
    let old = sh_git(dir, &["rev-parse", "--short=7", "HEAD"]);
    commit_file(dir, "a.txt", "two\n");
    let new = sh_git(dir, &["rev-parse", "--short=7", "HEAD"]);

    failed(&h, &task, &old).await;
    assert_eq!(cards(&h), Vec::<String>::new());

    set_intent(&h.store, &task.id, TaskIntent::Todo);
    failed(&h, &task, &new).await;
    assert_eq!(
        cards(&h),
        [format!(
            "PR acme/app#12: CI failed on {new} {URL}\nThe agent of \"Login\" ended before it heard this, and nobody is on it."
        )]
    );
}

#[tokio::test]
async fn news_of_a_pr_that_was_merged_meanwhile_is_no_card() {
    let h = H::new().await;
    let task = create(&h.store, json!({"title": "Login", "noRepo": true}));
    let worker = live_run(&h.store, Some(&task.id), RunRole::Worker);
    let head = format!("captain/{}", task.id);
    let review = change(
        "pr.changes_requested",
        "changes_requested@5",
        "changes requested by @kim",
        json!({"headRef": head}),
    );
    h.observe(
        &[("acme/app#12", json!({"state": "OPEN", "comments": []}))],
        &[("acme/app#12", review)],
    );
    settle().await;
    set_intent(&h.store, &task.id, TaskIntent::Done);
    h.observe(&[("acme/app#12", json!({"state": "MERGED"}))], &[]);
    ended(&h, worker.id);
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        wait().await;
    }
    let bodies: Vec<String> = h.open_asks().into_iter().map(|a| a.body).collect();
    assert!(!bodies.iter().any(|b| b.contains("@kim")), "{bodies:?}");
}

#[tokio::test]
async fn a_leaders_copy_of_the_news_is_no_second_card() {
    let h = H::new().await;
    let root = create(&h.store, json!({"title": "root", "noRepo": true}));
    let of_root = json!({"title": "leaf", "noRepo": true, "parentId": root.id});
    let leaf = create(&h.store, of_root);
    let leader = live_run(&h.store, Some(&root.id), RunRole::Leader);
    let worker = live_run(&h.store, Some(&leaf.id), RunRole::Worker);
    h.watch(json!({"taskId": leaf.id, "match": {"kind": {"eq": "pr.commented"}}, "actions": [{"do": "wake_run"}, {"do": "wake_leader"}]}));
    let words = "new review by @kim";
    // As in `failed`: on a busy machine they heard it before they had ended here.
    tokio::time::pause();
    h.observe(
        &[("acme/app#12", json!({"state": "OPEN"}))],
        &[(
            "acme/app#12",
            change("pr.commented", "review@5", words, json!({})),
        )],
    );
    settle().await;
    for t in [&leaf, &root] {
        set_intent(&h.store, &t.id, TaskIntent::Done);
    }
    ended(&h, worker.id);
    ended(&h, leader.id);
    tokio::time::resume();
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        wait().await;
    }
    let bodies = h.open_asks().into_iter().map(|a| a.body);
    let about: Vec<String> = bodies.filter(|b| b.contains(words)).collect();
    assert_eq!(about.len(), 1, "{about:?}");
    assert!(!about[0].contains("FYI"), "{about:?}");
}

/// Its agent ended before it heard `words` of the review `key`.
async fn reviewed(h: &H, task: &Task, key: &str, words: &str, pr: &Value) {
    let worker = live_run(&h.store, Some(&task.id), RunRole::Worker);
    let head = json!({"headRef": format!("captain/{}", task.id)});
    tokio::time::pause();
    h.observe(
        &[("acme/app#12", pr.clone())],
        &[("acme/app#12", change("pr.commented", key, words, head))],
    );
    settle().await;
    set_intent(&h.store, &task.id, TaskIntent::Done);
    ended(h, worker.id);
    tokio::time::resume();
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        wait().await;
    }
}

/// A colleague's "Thanks, all three are settled." was a red card, and it stayed after the merge
/// (real Claude, 12/25).
#[tokio::test]
async fn an_approval_is_no_card_and_a_merge_closes_the_card_about_a_review() {
    let h = H::new().await;
    let task = create(&h.store, json!({"title": "Login", "noRepo": true}));
    let about = |h: &H| {
        let all = h.open_asks().into_iter().map(|a| a.body);
        all.filter(|b| b.contains("@kim")).collect::<Vec<_>>()
    };
    let open = json!({"state": "OPEN", "comments": []});
    reviewed(
        &h,
        &task,
        "review@5",
        "approved by @kim with a comment",
        &open,
    )
    .await;
    assert_eq!(about(&h), Vec::<String>::new());
    set_intent(&h.store, &task.id, TaskIntent::Todo);
    reviewed(&h, &task, "review@6", "new review by @kim", &open).await;
    assert_eq!(about(&h).len(), 1);
    h.watch.subscriptions.service.retire_finished().unwrap();
    assert_eq!(about(&h).len(), 1, "still open");
    h.rt.clock.advance(1_000);
    h.observe(&[("acme/app#12", json!({"state": "MERGED"}))], &[]);
    h.watch.subscriptions.service.retire_finished().unwrap();
    assert_eq!(about(&h), Vec::<String>::new());
}

/// "Dana 那条我自己回", and the answer they then wrote on GitHub was a red card (real Claude, 12/26).
#[tokio::test]
async fn what_the_person_wrote_themselves_is_for_quoll_and_no_card() {
    let h = H::new().await;
    let task = create(&h.store, json!({"title": "Login", "noRepo": true}));
    let snapshot = json!({"state": "OPEN", "viewer": "luke", "comments": []});
    let cards = |h: &H| {
        let all = h.open_asks().into_iter().map(|a| a.body);
        all.filter(|b| b.contains("new comment by @")).count()
    };
    let comment = async |key: &str, who: &str| {
        let words = format!("new comment by @{who}");
        reviewed(&h, &task, key, &words, &snapshot).await;
        set_intent(&h.store, &task.id, TaskIntent::Todo);
    };
    // Quoll does not run: nobody else would tell them.
    comment("comment@1", "luke").await;
    assert_eq!(cards(&h), 1);
    live_run(&h.store, None, RunRole::Captain);
    comment("comment@2", "luke").await;
    assert_eq!(cards(&h), 1);
    let told = |c: &RunCall| matches!(c, RunCall::Notify(t) if t.contains("themselves"));
    assert_eq!(h.runs.calls().iter().filter(|c| told(c)).count(), 1);
    comment("comment@3", "lukes-friend").await;
    assert_eq!(cards(&h), 2);
}

/// "照 Judith 说的改" was done, and a card said that nobody was on her review (real Claude, 12/26).
#[tokio::test]
async fn the_review_that_a_task_was_made_from_is_no_card() {
    let h = H::new().await;
    let about = async |title: &str, at: &str| {
        let task = create(&h.store, json!({"title": title, "noRepo": true}));
        let said = json!([{"id": "5", "kind": "review", "author": "judith", "at": at}]);
        let pr = json!({"state": "OPEN", "comments": said});
        let key = format!("review@{title}{at}");
        let before = h.open_asks().len();
        reviewed(&h, &task, &key, "changes requested by @judith", &pr).await;
        h.open_asks().len() - before
    };
    let (old, new) = ("2020-01-01T00:00:00Z", "2999-01-01T00:00:00Z");
    assert_eq!(about("Change #12 as asked", old).await, 0);
    assert_eq!(about("Change #12 as asked", new).await, 1);
    assert_eq!(about("Something else", old).await, 1);
}

/// Two agents solved one conflict, and the second result conflicted with the first (real Claude,
/// 12/25).
#[tokio::test]
async fn the_news_of_a_conflict_names_the_subtask_that_solved_it() {
    let h = H::new().await;
    let ws = h.dir.path().join("ws");
    init_repo(&ws);
    let hub = h.dir.path().join("hub.git");
    let hub = hub.to_str().unwrap();
    sh_git(&ws, &["clone", "-q", "--bare", ".", hub]);
    sh_git(&ws, &["remote", "add", "origin", hub]);
    let root = create(
        &h.store,
        json!({"title": "Shop", "repo": ws.to_str().unwrap()}),
    );
    let wr = h.worktrees.ensure(&root.id).await.unwrap();
    commit_file(Path::new(&wr.path), "a.txt", "mine\n");
    let kid = create(&h.store, json!({"title": "Merge it", "parentId": root.id}));
    let wk = h.worktrees.ensure(&kid.id).await.unwrap();
    commit_file(&ws, "a.txt", "theirs\n");
    sh_git(&ws, &["push", "-q", "origin", "HEAD:main"]);
    let main = sh_git(&ws, &["rev-parse", "HEAD"]);
    let solve = ["merge", "-q", "--no-edit", "-X", "ours", &main];
    sh_git(Path::new(&wk.path), &solve);

    let worker = live_run(&h.store, Some(&root.id), RunRole::Worker);
    h.watch(json!({"taskId": root.id, "match": {"kind": {"eq": "pr.conflict"}}, "actions": [{"do": "wake_run"}]}));
    let c = change(
        "pr.conflict",
        "conflict@abc",
        "conflicts with its base",
        json!({}),
    );
    h.observe(
        &[("acme/app#12", json!({"state": "OPEN", "baseRef": "main"}))],
        &[("acme/app#12", c)],
    );
    for _ in 0..40 {
        wait().await;
        if !h.sends().is_empty() {
            break;
        }
    }
    let sends = h.sends();
    assert_eq!(sends.len(), 1, "{sends:?}");
    assert_eq!(sends[0].0, worker.id);
    assert!(
        sends[0].1.contains("\"Merge it\" has this conflict"),
        "{sends:?}"
    );
}
