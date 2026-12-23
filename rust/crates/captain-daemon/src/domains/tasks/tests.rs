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
async fn a_tree_gives_the_start_of_long_texts_when_asked() {
    let h = Harness::new(true).await;
    let long = "日志".repeat(1000);
    h.ok("task.create", json!({"title": "long", "brief": long}))
        .await;
    h.ok(
        "task.create",
        json!({"title": "short", "brief": "日志", "acceptance": "ok"}),
    )
    .await;
    let t = h.ok("task.tree", json!({"maxText": 3})).await;
    assert_eq!(t["nodes"][0]["brief"], "日志日");
    assert_eq!(t["nodes"][0]["textCut"], true);
    assert_eq!(t["nodes"][1]["brief"], "日志");
    assert_eq!(t["nodes"][1].get("textCut"), None);
    // An app from before 1.43.0 does not ask and must get all of it: it saves what it shows.
    let t = h.ok("task.tree", json!({})).await;
    assert_eq!(t["nodes"][0]["brief"], long);
    assert_eq!(t["nodes"][0].get("textCut"), None);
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
async fn agents_write_short_titles_and_the_person_any() {
    let h = Harness::new(true).await;
    let long = "Fix the login page and its retries";
    let root = h.ok("task.create", json!({"title": long})).await["task"].clone();
    let id = root["id"].as_str().unwrap();
    let captain = h.agent(RunRole::Captain, None);
    let leader = h.agent(RunRole::Leader, Some(id));
    for (by, method, p) in [
        (&captain, "task.create", json!({"title": long})),
        (
            &leader,
            "task.create",
            json!({"title": long, "parentId": id}),
        ),
        (
            &captain,
            "task.update",
            json!({"id": id, "patch": {"title": format!("{long} now")}, "expectVersion": 1}),
        ),
    ] {
        let e = h
            .call_as(by, method, p, CallOptions::default())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Validation, "{method}");
        assert!(e.message.contains("title is too long"), "{}", e.message);
    }
    // Its other fields can still be changed, with the person's long title sent along.
    let p =
        json!({"id": id, "patch": {"title": long, "brief": "b"}, "expectVersion": root["version"]});
    let kept = h
        .call_as(&captain, "task.update", p, CallOptions::default())
        .await
        .unwrap();
    assert_eq!(kept["task"]["title"], long);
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
async fn archive_keeps_uncommitted_work_and_delete_says_it_goes() {
    let h = Harness::new(true).await;
    let t = h.ok("task.create", json!({"title": "root"})).await;
    let id = t["task"]["id"].as_str().unwrap().to_owned();
    let w = h.domains.worktrees.ensure(&id).await.unwrap();
    let wip = Path::new(&w.path).join("wip.txt");
    std::fs::write(&wip, "x").unwrap();
    let a = h.ok("task.archive", json!({"id": id})).await;
    assert_eq!(a, json!({"archived": 1, "worktreesRemoved": 1}));
    assert!(!Path::new(&w.path).exists());
    // Deleting the archived task would lose it: refused, naming the task and its files.
    let e = h.user("task.delete", json!({"id": id})).await.unwrap_err();
    assert_eq!(e.code, ErrorCode::Forbidden);
    assert_eq!(
        e.data.unwrap()["dirtyWorktrees"],
        json!([{"taskId": id, "title": "root", "path": w.path, "files": ["wip.txt"]}])
    );
    h.ok("task.unarchive", json!({"id": id})).await;
    // The file exists a moment before git has written its content.
    for _ in 0..600 {
        if std::fs::read_to_string(&wip).is_ok_and(|t| t == "x") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(std::fs::read_to_string(&wip).unwrap(), "x");
    // A second archive that is forced drops it; the delete then has nothing to refuse.
    h.ok("task.archive", json!({"id": id, "force": true})).await;
    h.ok("task.delete", json!({"id": id})).await;
}

/// The daemon ended after the task was archived and before its worktree was removed.
#[tokio::test]
async fn a_restart_finishes_an_archive_that_was_cut_off() {
    let h = Harness::new(true).await;
    let mut ids = Vec::new();
    for title in ["archived", "at work"] {
        let t = h.ok("task.create", json!({"title": title})).await;
        ids.push(t["task"]["id"].as_str().unwrap().to_owned());
    }
    let w = h.domains.worktrees.ensure(&ids[0]).await.unwrap();
    let other = h.domains.worktrees.ensure(&ids[1]).await.unwrap();
    let wip = Path::new(&w.path).join("wip.txt");
    std::fs::write(&wip, "x").unwrap();
    let state = h.domains.worktrees.inspect(&ids[0]).await.unwrap();
    h.domains.worktrees.save_dirty(&state, false).await.unwrap();
    let p = captain_core::domains::tasks::IdParams::new(ids[0].clone());
    h.domains
        .tasks
        .store
        .command_as("user", |c, ctx| c.task_archive(ctx, &p))
        .unwrap();
    assert!(wip.exists());
    h.domains.tasks.run_pending_cleanups().await.unwrap();
    assert!(!Path::new(&w.path).exists());
    assert!(Path::new(&other.path).exists());
    h.ok("task.unarchive", json!({"id": ids[0]})).await;
    for _ in 0..600 {
        if std::fs::read_to_string(&wip).is_ok_and(|t| t == "x") {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
    }
    assert_eq!(std::fs::read_to_string(&wip).unwrap(), "x");
}

/// It ended while git was deleting that worktree, which takes a while with dependencies in it:
/// what git had deleted by then was kept as the task's own work, and came back with the task.
#[tokio::test]
async fn files_a_cut_off_archive_deleted_come_back_with_the_task() {
    for gone in ["README.md", ".git"] {
        let h = Harness::new(true).await;
        let t = h.ok("task.create", json!({"title": "archived"})).await;
        let id = t["task"]["id"].as_str().unwrap().to_owned();
        let w = h.domains.worktrees.ensure(&id).await.unwrap();
        let (wip, readme) = (
            Path::new(&w.path).join("wip.txt"),
            Path::new(&w.path).join("README.md"),
        );
        assert!(readme.exists());
        std::fs::write(&wip, "x").unwrap();
        let state = h.domains.worktrees.inspect(&id).await.unwrap();
        h.domains.worktrees.save_dirty(&state, false).await.unwrap();
        let p = captain_core::domains::tasks::IdParams::new(id.clone());
        h.domains
            .tasks
            .store
            .command_as("user", |c, ctx| c.task_archive(ctx, &p))
            .unwrap();
        std::fs::remove_file(Path::new(&w.path).join(gone)).unwrap();
        h.domains.tasks.run_pending_cleanups().await.unwrap();
        assert!(!Path::new(&w.path).exists(), "{gone}");
        h.ok("task.unarchive", json!({"id": id})).await;
        for _ in 0..200 {
            if wip.exists() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert!(wip.exists() && readme.exists(), "{gone}");
    }
}

#[tokio::test]
async fn delete_with_force_takes_kept_work_with_it() {
    let h = Harness::new(true).await;
    let t = h.ok("task.create", json!({"title": "root"})).await;
    let id = t["task"]["id"].as_str().unwrap().to_owned();
    let w = h.domains.worktrees.ensure(&id).await.unwrap();
    std::fs::write(Path::new(&w.path).join("wip.txt"), "x").unwrap();
    h.ok("task.archive", json!({"id": id})).await;
    let refs = || crate::testkit::sh_git(&h.ws, &["for-each-ref", "refs/captain"]);
    assert!(refs().contains(&id), "{}", refs());
    h.ok("task.delete", json!({"id": id, "force": true})).await;
    assert!(refs().is_empty(), "{}", refs());
}

#[tokio::test]
async fn delete_refuses_dirty_worktrees_and_cleans_up() {
    let h = Harness::new(true).await;
    let t = h.ok("task.create", json!({"title": "root"})).await;
    let id = t["task"]["id"].as_str().unwrap().to_owned();
    let w = h.domains.worktrees.ensure(&id).await.unwrap();
    std::fs::write(Path::new(&w.path).join("wip.txt"), "x").unwrap();
    let e = h.user("task.delete", json!({"id": id})).await.unwrap_err();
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
    // #658: an agent's bare `capi comment list` lists its own tree; the person must say which.
    let leader = h.agent(RunRole::Leader, Some(&id));
    let mine = h
        .call_as(&leader, "comment.list", json!({}), CallOptions::default())
        .await
        .unwrap();
    assert_eq!(mine, l);
    assert!(h.user("comment.list", json!({})).await.is_err());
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
    assert!(asks[0].body.starts_with(super::orphans::ORPHAN_ASK));
    assert!(asks[0].body.contains(stray.to_str().unwrap()));
    assert!(stray.exists());

    // The card follows what is on disk, whoever removed it.
    let open = || {
        let p = captain_core::AskListParams {
            state: Some(captain_core::AskState::Open),
            ..Default::default()
        };
        h.store.query(|c| c.ask_list(&p)).unwrap().items
    };
    let other = stray.with_file_name("r_0123456789abcdef0123456789abcdee");
    std::fs::create_dir_all(&other).unwrap();
    std::fs::remove_dir_all(&stray).unwrap();
    h.domains.tasks.run_pending_cleanups().await.unwrap();
    let now = open();
    assert_eq!(now.len(), 1);
    assert!(now[0].body.contains(other.to_str().unwrap()));
    let gone = vec![other.to_str().unwrap().to_owned()];
    h.domains.tasks.remove_orphans(gone).await.unwrap();
    assert!(!other.exists() && open().is_empty());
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

/// Luke 12/19: an agent points a tree only at repositories under the workspace.
mod repo_outside_the_workspace {
    use std::path::{Path, PathBuf};

    use captain_core::{AskKind, RunRole};
    use captain_protocol::ErrorCode;
    use serde_json::{Value, json};

    use crate::caller::Caller;
    use crate::domain::CallOptions;
    use crate::testkit::{Harness, RunCall, init_repo, settle};

    async fn setup() -> (Harness, PathBuf, String, i64) {
        let h = Harness::new(false).await;
        init_repo(&h.ws.join("app"));
        let outside = h.dir.path().join("outside");
        init_repo(&outside);
        let t = h
            .ok(
                "task.create",
                json!({"title": "t", "phase": "draft", "brief": "b", "acceptance": "a"}),
            )
            .await;
        let id = t["task"]["id"].as_str().unwrap().to_owned();
        let v = t["task"]["version"].as_i64().unwrap();
        (h, outside, id, v)
    }

    async fn set(
        h: &Harness,
        who: &Caller,
        id: &str,
        v: i64,
        repo: &str,
    ) -> Result<Value, captain_protocol::ErrorBody> {
        h.call_as(
            who,
            "task.update",
            json!({"id": id, "expectVersion": v, "patch": {"repo": repo}}),
            CallOptions::default(),
        )
        .await
    }

    fn task(h: &Harness, id: &str) -> captain_core::Task {
        h.store.query(|c| c.task_get(id)).unwrap().task.task
    }

    fn open_asks(h: &Harness) -> Vec<captain_core::Ask> {
        h.store
            .query(|c| c.ask_list(&captain_core::AskListParams::default()))
            .unwrap()
            .items
            .into_iter()
            .filter(|a| a.state == captain_core::AskState::Open)
            .collect()
    }

    #[tokio::test]
    async fn captain_outside_asks_the_user_and_allow_applies_it() {
        let (h, outside, id, v) = setup().await;
        let captain = h.agent(RunRole::Captain, None);
        let e = set(&h, &captain, &id, v, outside.to_str().unwrap())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Forbidden);
        assert!(e.hint.clone().unwrap().contains("Needs you"), "{e:?}");
        assert_eq!(task(&h, &id).repo, None, "not applied");
        // A retry does not stack asks.
        set(&h, &captain, &id, v, outside.to_str().unwrap())
            .await
            .unwrap_err();
        let asks = open_asks(&h);
        assert_eq!(asks.len(), 1, "{asks:?}");
        let ask = &asks[0];
        assert_eq!(ask.kind, AskKind::Permission);
        assert_eq!(ask.route_to, "user");
        assert_eq!(ask.task_id.as_deref(), Some(id.as_str()));
        let real = std::fs::canonicalize(&outside).unwrap();
        assert!(ask.body.contains(real.to_str().unwrap()), "{}", ask.body);
        // Only the person decides, and their Allow sets it as them.
        h.ok("ask.decide", json!({"id": ask.id, "decision": "allow"}))
            .await;
        // Applied in the background (git checks the repository first).
        for _ in 0..3000 {
            if task(&h, &id).repo.is_some() {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        settle().await;
        let t = task(&h, &id);
        assert_eq!(t.repo.as_deref(), real.to_str());
        let told = h.runs.calls();
        assert!(
            told.iter()
                .any(|c| matches!(c, RunCall::Notify(t) if t.contains("allowed"))),
            "{told:?}"
        );
        // Set by the person: the tree may run there.
        h.ok(
            "plan.approve",
            json!({"id": id, "expectVersion": t.version}),
        )
        .await;
        h.domains.worktrees.ensure(&id).await.unwrap();
    }

    #[tokio::test]
    async fn deny_changes_nothing() {
        let (h, outside, id, v) = setup().await;
        let captain = h.agent(RunRole::Captain, None);
        set(&h, &captain, &id, v, outside.to_str().unwrap())
            .await
            .unwrap_err();
        let ask = open_asks(&h).remove(0);
        h.ok("ask.decide", json!({"id": ask.id, "decision": "deny"}))
            .await;
        settle().await;
        settle().await;
        assert_eq!(task(&h, &id).repo, None);
        assert_eq!(task(&h, &id).version, v);
    }

    #[tokio::test]
    async fn inside_the_workspace_and_the_user_are_applied() {
        let (h, outside, id, v) = setup().await;
        let leader = h.agent(RunRole::Leader, Some(&id));
        let ok = set(&h, &leader, &id, v, "app").await.unwrap();
        assert_eq!(ok["task"]["repo"], "app");
        let abs = h.ws.join("app");
        let ok = set(&h, &leader, &id, v + 1, abs.to_str().unwrap())
            .await
            .unwrap();
        assert_eq!(ok["task"]["repo"], abs.to_str().unwrap());
        let ok = set(&h, &Caller::user(), &id, v + 2, outside.to_str().unwrap())
            .await
            .unwrap();
        assert_eq!(ok["task"]["repo"], outside.to_str().unwrap());
        assert!(open_asks(&h).is_empty());
    }

    #[tokio::test]
    async fn a_symlink_or_dotdot_out_of_the_workspace_is_outside() {
        let (h, outside, id, v) = setup().await;
        std::os::unix::fs::symlink(&outside, h.ws.join("link")).unwrap();
        let worker = h.agent(RunRole::Worker, Some(&id));
        for repo in ["link", "../outside"] {
            let e = set(&h, &worker, &id, v, repo).await.unwrap_err();
            assert_eq!(e.code, ErrorCode::Forbidden, "{repo}");
        }
        assert_eq!(task(&h, &id).repo, None);
        // Both name the same place: one ask.
        assert_eq!(open_asks(&h).len(), 1);
    }

    #[tokio::test]
    async fn captain_cannot_create_a_tree_outside() {
        let (h, outside, _, _) = setup().await;
        let captain = h.agent(RunRole::Captain, None);
        let e = h
            .call_as(
                &captain,
                "task.create",
                json!({"title": "x", "repo": outside.to_str().unwrap()}),
                CallOptions::default(),
            )
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Forbidden);
    }

    #[tokio::test]
    async fn a_worktree_is_not_made_in_an_agent_set_repo_outside() {
        // A database written before this check (or by another path): the daemon checks again
        // before `git worktree add` runs the repository's filters.
        let (h, outside, id, v) = setup().await;
        let p = captain_core::domains::tasks::UpdateParams {
            id: id.clone(),
            expect_version: v,
            patch: captain_core::TaskPatch {
                repo: Some(Some(outside.to_str().unwrap().to_owned())),
                ..captain_core::TaskPatch::default()
            },
        };
        h.store
            .command_as("captain", |c, ctx| c.task_update(ctx, &p))
            .unwrap();
        let e = h.domains.worktrees.ensure(&id).await.unwrap_err();
        assert_eq!(e.code(), ErrorCode::Forbidden);
        // Captain's home is never a repository, whoever names it.
        let home: &Path = &h.rt.config.worktrees_dir;
        std::fs::create_dir_all(home).unwrap();
        let e = set(&h, &Caller::user(), &id, v + 1, home.to_str().unwrap())
            .await
            .unwrap_err();
        assert_eq!(e.code, ErrorCode::Validation);
    }
}

#[tokio::test]
async fn a_deadlock_refusal_names_tasks_by_title() {
    // Desktop acceptance 12/20: the person read raw task ids in the plan view's refusal.
    let h = Harness::new(false).await;
    let new = |title: &'static str, parent: Option<String>| {
        let h = &h;
        async move {
            let mut p = json!({"title": title, "phase": "draft"});
            match parent {
                Some(id) => p["parentId"] = json!(id),
                None => p["noRepo"] = json!(true),
            }
            h.ok("task.create", p).await["task"]["id"]
                .as_str()
                .unwrap()
                .to_owned()
        }
    };
    let p = new("Backend", None).await;
    let c = new("Schema", Some(p.clone())).await;
    let x = new("Frontend", None).await;
    h.ok("task.addDep", json!({"blockerId": p, "blockedId": x}))
        .await;
    let e = h
        .user("task.addDep", json!({"blockerId": x, "blockedId": c}))
        .await
        .unwrap_err();
    assert!(e.message.contains("deadlock"), "{}", e.message);
    assert!(e.message.contains("\"Schema\""), "{}", e.message);
    let data = e.data.unwrap();
    let ids = data["deadlocked"].as_array().unwrap();
    assert!(ids.contains(&json!(c)));
    for id in ids {
        assert!(!e.message.contains(id.as_str().unwrap()), "{}", e.message);
    }
}

/// Exploratory testing 12/22 (X5, X8, X9, X11, X12): each of these was taken, and failed later or
/// broke a terminal.
#[tokio::test]
async fn what_could_not_run_is_refused_when_it_is_set() {
    let h = Harness::new(true).await;
    let t = h
        .ok(
            "task.create",
            json!({"title": "\u{1b}[31mfix\u{7}\nlogin ", "brief": "b"}),
        )
        .await["task"]
        .clone();
    assert_eq!(t["title"], "fix login");
    let long = "x".repeat(100_000);
    for (bad, says) in [
        (json!({"title": " \u{200b}"}), "a task needs a title"),
        (json!({"model": "sonet"}), "did you mean sonnet?"),
        (json!({"model": ""}), "a model is one word"),
        (json!({"effort": "banana"}), "there is no effort"),
        (json!({"brief": long.clone() + "x"}), "too long to start"),
        // Alone it fits; with the brief the task already has it does not.
        (json!({"acceptance": long}), "too long to start"),
    ] {
        let set = json!({"id": t["id"], "expectVersion": t["version"], "patch": bad});
        let e = h.user("task.update", set).await.unwrap_err();
        assert_eq!(e.code, ErrorCode::Validation);
        assert!(e.message.contains(says), "{}", e.message);
        assert!(e.hint.is_some());
        let mut new = json!({"title": "n", "brief": "b"});
        new.as_object_mut()
            .unwrap()
            .extend(bad.as_object().unwrap().clone());
        let e = h.user("task.create", new).await.unwrap_err();
        assert!(e.message.contains(says), "{}", e.message);
    }
    let set = json!({"id": t["id"], "expectVersion": t["version"],
        "patch": {"model": "gpt-9", "effort": "max"}});
    assert_eq!(h.ok("task.update", set).await["task"]["model"], "gpt-9");
}

/// Whether finished work ships anyway is a remark: not being able to tell must not keep the task
/// (12/23: both were refused with git's own error).
#[tokio::test]
async fn a_subtask_goes_also_when_git_cannot_tell_whether_its_work_ships() {
    use crate::testkit::sh_git;
    for repo_moved in [true, false] {
        let h = Harness::new(true).await;
        let new = |v| crate::testkit::create(&h.store, v);
        let root = new(json!({"title": "root"})).id;
        let a = new(json!({"title": "a", "parentId": root}));
        let b = new(json!({"title": "b", "parentId": root})).id;
        let w = h.domains.worktrees.ensure(&root).await.unwrap();
        if repo_moved {
            std::fs::rename(&h.ws, h.dir.path().join("elsewhere")).unwrap();
        } else {
            let path = std::path::Path::new(&w.path);
            sh_git(path, &["checkout", "-q", "--detach"]);
            sh_git(path, &["branch", "-D", &w.branch]);
        }
        let cancel =
            json!({"id": a.id, "expectVersion": a.version, "patch": {"intent": "cancelled"}});
        let out = h.ok("task.update", cancel).await;
        assert_eq!(out["task"]["intent"], "cancelled");
        h.ok("task.delete", json!({"id": b})).await;
    }
}
