#![allow(clippy::many_single_char_names)]

use std::path::Path;

use captain_core::RunRole;
use captain_protocol::ErrorCode;
use serde_json::json;

use crate::domain::CallOptions;
use crate::testkit::{Harness, commit_file};

#[tokio::test]
async fn create_needs_a_place_to_run() {
    // §15.2 / PR #155: a workspace that is not a repository needs --repo or --no-repo.
    let h = Harness::new(false).await;
    let e = h
        .user("task.create", json!({"title": "x"}))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Validation);
    assert!(e.hint.unwrap().contains("--no-repo"));
    let t = h
        .ok("task.create", json!({"title": "x", "noRepo": true}))
        .await;
    assert_eq!(t["task"]["noRepo"], true);
    // A draft may settle it later; approving it then names the fix.
    let d = h
        .ok("task.create", json!({"title": "d", "phase": "draft"}))
        .await;
    let id = d["task"]["id"].as_str().unwrap();
    let v = d["task"]["version"].as_i64().unwrap();
    let e = h
        .user("plan.approve", json!({"id": id, "expectVersion": v}))
        .await
        .unwrap_err();
    assert!(e.hint.unwrap().contains(&format!("capi task set {id}")));
    let e = h
        .user("task.create", json!({"title": "y", "repo": "nope"}))
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Validation);
}

#[tokio::test]
async fn captain_plans_drafts_and_leaders_cannot_approve_their_own() {
    let h = Harness::new(true).await;
    let captain = h.agent(RunRole::Captain, None);
    let t = h
        .call_as(
            &captain,
            "task.create",
            json!({"title": "plan", "brief": "do it", "acceptance": "it is done"}),
            CallOptions::default(),
        )
        .await
        .unwrap();
    assert_eq!(
        t["task"]["phase"], "draft",
        "Luke 12/16: Captain's tree is a plan"
    );
    let root = t["task"]["id"].as_str().unwrap().to_owned();
    let v = t["task"]["version"].as_i64().unwrap();
    let leader = h.agent(RunRole::Leader, Some(&root));
    let e = h
        .call_as(
            &leader,
            "plan.approve",
            json!({"id": root, "expectVersion": v}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Forbidden);
    let ok = h
        .ok("plan.approve", json!({"id": root, "expectVersion": v}))
        .await;
    assert_eq!(ok["task"]["phase"], "approved");
}

#[tokio::test]
async fn agents_are_limited_in_depth() {
    let h = Harness::new(true).await;
    let mut parent = h.ok("task.create", json!({"title": "0"})).await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    for i in 1..5 {
        parent = h
            .ok(
                "task.create",
                json!({"title": format!("{i}"), "parentId": parent}),
            )
            .await["task"]["id"]
            .as_str()
            .unwrap()
            .to_owned();
    }
    let leader = h.agent(RunRole::Leader, Some(&parent));
    let e = h
        .call_as(
            &leader,
            "task.create",
            json!({"title": "deep", "parentId": parent}),
            CallOptions::default(),
        )
        .await
        .unwrap_err();
    assert_eq!(e.code, ErrorCode::Forbidden);
    assert_eq!(e.data.unwrap()["limit"], "maxTreeDepth");
}

#[tokio::test]
async fn archive_refuses_dirty_worktrees_and_delete_cleans_up() {
    let h = Harness::new(true).await;
    let t = h.ok("task.create", json!({"title": "root"})).await;
    let id = t["task"]["id"].as_str().unwrap().to_owned();
    let w = h.domains.worktrees.ensure(&id).await.unwrap();
    std::fs::write(Path::new(&w.path).join("wip.txt"), "x").unwrap();
    let e = h.user("task.archive", json!({"id": id})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Forbidden);
    assert_eq!(e.data.unwrap()["dirtyWorktrees"][0]["files"][0], "wip.txt");
    commit_file(Path::new(&w.path), "wip.txt", "x");
    let a = h.ok("task.archive", json!({"id": id})).await;
    assert_eq!(a, json!({"archived": 1, "worktreesRemoved": 1}));
    assert!(!Path::new(&w.path).exists());
    h.ok("task.unarchive", json!({"id": id})).await;
    // Unmerged branch: kept unless asked.
    let dry = h
        .call_as(
            &crate::caller::Caller::user(),
            "task.delete",
            json!({"id": id}),
            CallOptions {
                dry_run: true,
                ..Default::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(dry["unmergedBranches"], json!([format!("captain/{id}")]));
    let d = h
        .ok("task.delete", json!({"id": id, "deleteBranches": true}))
        .await;
    assert_eq!(d["tasks"], 1);
    assert!(h.store.query(|c| c.task_get(&id)).is_err());
    let branches = crate::testkit::sh_git(&h.ws, &["branch", "--list", "captain/*"]);
    assert!(branches.is_empty(), "{branches}");
}

#[tokio::test]
async fn delete_takes_its_trials_worktrees_and_branches() {
    use captain_core::domains::trials::{CreateTrialParams, NewTrialVariant};
    let h = Harness::new(true).await;
    let t = h.ok("task.create", json!({"title": "leaf"})).await;
    let id = t["task"]["id"].as_str().unwrap().to_owned();
    let base = crate::testkit::sh_git(&h.ws, &["rev-parse", "HEAD"]);
    let mut variants = Vec::new();
    for k in [1, 2] {
        let path = format!("{}-try-{k}", h.domains.worktrees.path_for(&id));
        let branch = format!("captain/{id}-try-{k}");
        crate::testkit::sh_git(
            &h.ws,
            &["worktree", "add", "-q", "-b", &branch, &path, &base],
        );
        std::fs::write(Path::new(&path).join("wip.txt"), "x").unwrap();
        variants.push(NewTrialVariant {
            model: "haiku".into(),
            effort: None,
            branch,
            worktree_path: path,
        });
    }
    let p = CreateTrialParams {
        task_id: id.clone(),
        brief_snapshot: "b".into(),
        brief_hash: "h".into(),
        base_sha: base,
        budget_usd: 1.0,
        verifier_model: "haiku".into(),
        variants: variants.clone(),
        id: None,
    };
    h.store
        .command_as("user", |c, ctx| c.trial_create(ctx, &p))
        .unwrap();
    // Live variants are not orphans.
    assert!(h.domains.worktrees.orphans().unwrap().is_empty());
    h.ok("task.delete", json!({"id": id})).await;
    for v in &variants {
        assert!(!Path::new(&v.worktree_path).exists(), "{}", v.worktree_path);
    }
    let branches = crate::testkit::sh_git(&h.ws, &["branch", "--list", "captain/*"]);
    assert!(branches.is_empty(), "{branches}");
    let stats = h.ok("trial.stats", json!({"since": "30d"})).await;
    assert_eq!(stats, json!({"groups": []}));
}

#[tokio::test]
async fn comments_plan_and_commits_answer_in_protocol_shape() {
    let h = Harness::new(true).await;
    let t = h
        .ok(
            "task.create",
            json!({"title": "root", "brief": "do the thing"}),
        )
        .await;
    let id = t["task"]["id"].as_str().unwrap().to_owned();
    let c = h
        .ok(
            "comment.add",
            json!({"taskId": id, "field": "brief", "quote": "the thing", "body": "which thing?"}),
        )
        .await;
    let thread = c["thread"]["id"].as_str().unwrap().to_owned();
    h.ok(
        "comment.reply",
        json!({"threadId": thread, "body": "this one"}),
    )
    .await;
    h.ok("comment.resolve", json!({"threadId": thread})).await;
    let l = h.ok("comment.list", json!({"rootId": id})).await;
    assert_eq!(l["threads"][0]["state"], "resolved");
    h.ok("plan.get", json!({"id": id})).await;
    let commits = h.ok("task.commits", json!({"id": id})).await;
    assert_eq!(commits["items"], json!([]));
    h.ok("verdict.list", json!({"taskId": id})).await;
    let repos = h.ok("system.repos", json!({})).await;
    assert_eq!(repos["workspaceIsRepo"], true);
    let o = h.ok("system.orphans", json!({})).await;
    assert_eq!(o, json!({"runDirs": [], "worktrees": []}));
}

#[tokio::test]
async fn startup_asks_once_about_orphans_and_deletes_nothing() {
    let h = Harness::new(true).await;
    let stray =
        h.rt.config
            .runs_dir
            .join("r_0123456789abcdef0123456789abcdef");
    std::fs::create_dir_all(&stray).unwrap();
    h.domains.tasks.run_pending_cleanups().await.unwrap();
    h.domains.tasks.run_pending_cleanups().await.unwrap();
    let asks = h
        .store
        .query(|c| c.ask_list(&captain_core::AskListParams::default()))
        .unwrap()
        .items;
    assert_eq!(asks.len(), 1);
    assert!(asks[0].body.starts_with(super::ORPHAN_ASK));
    assert!(asks[0].body.contains(stray.to_str().unwrap()));
    assert!(stray.exists());
}

#[tokio::test]
async fn plan_approve_and_pick_preview_without_side_effects() {
    // §10.3: a dry run returns the would-be result; the review stays open, nothing is written.
    let h = Harness::new(true).await;
    let t = h
        .ok(
            "task.create",
            json!({"title": "plan", "phase": "draft", "brief": "b", "acceptance": "a"}),
        )
        .await;
    let root = t["task"]["id"].as_str().unwrap().to_owned();
    let mut options = Vec::new();
    for title in ["A", "B"] {
        let o = h
            .ok(
                "task.create",
                json!({"title": title, "parentId": root, "option": true, "phase": "draft"}),
            )
            .await;
        options.push(o["task"]["id"].as_str().unwrap().to_owned());
    }
    let single = h
        .ok(
            "task.create",
            json!({"title": "one", "phase": "draft", "brief": "b", "acceptance": "a"}),
        )
        .await["task"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    h.ok("plan.submit", json!({"id": single})).await;
    let preview = |method: &'static str, id: String| {
        let h = &h;
        async move {
            h.call_as(
                &crate::caller::Caller::user(),
                method,
                json!({"id": id, "expectVersion": 0}),
                CallOptions {
                    dry_run: true,
                    ..CallOptions::default()
                },
            )
            .await
            .unwrap()
        }
    };
    let picked = preview("plan.pick", options[0].clone()).await;
    assert_eq!(picked["dropped"], json!([options[1]]));
    let approved = preview("plan.approve", single.clone()).await;
    assert_eq!(approved["task"]["phase"], "approved");
    crate::testkit::settle().await;
    let task = h.ok("task.get", json!({"id": single})).await;
    assert_eq!(task["task"]["phase"], "draft");
    assert_eq!(task["task"]["version"], 0);
    for id in &options {
        let o = h.ok("task.get", json!({"id": id})).await;
        assert!(o["task"]["archivedAt"].is_null(), "{o}");
    }
    let asks = h.ok("ask.list", json!({"taskId": single})).await;
    assert_eq!(asks["items"][0]["kind"], "plan_review");
    assert_eq!(asks["items"][0]["state"], "open");
}
