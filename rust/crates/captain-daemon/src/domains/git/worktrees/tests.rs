use std::path::Path;

use serde_json::json;

use super::state::{is_sha, status_path};
use super::*;
use crate::runtime::Runtime;
use crate::testkit::{
    commit_file, create, init_repo, runtime_at, runtime_with, set_intent, sh_git, store,
};

mod redirected;
mod trials;

#[test]
fn build_junk_is_only_caches() {
    for p in [
        "__pycache__/wc.cpython-312.pyc",
        "src/__pycache__/x.pyc",
        "tests/.pytest_cache/v/cache/nodeids",
        "a.pyc",
        ".DS_Store",
        "web/node_modules/x/index.js",
    ] {
        assert!(is_build_junk(p), "{p}");
    }
    for p in ["wc.py", "notes/todo.md", "pycache.md", "a.pyc.md"] {
        assert!(!is_build_junk(p), "{p}");
    }
}

pub(in crate::domains::git) struct Fx {
    pub(in crate::domains::git) tmp: tempfile::TempDir,
    pub(in crate::domains::git) rt: Arc<Runtime>,
    pub(in crate::domains::git) store: Arc<Store>,
    pub(in crate::domains::git) wt: Arc<Worktrees>,
    problems: Arc<Mutex<Vec<MergeProblem>>>,
}

pub(in crate::domains::git) fn fx() -> Fx {
    fx_with(&[])
}

pub(in crate::domains::git) fn fx_with(vars: &[(&str, &str)]) -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    init_repo(&ws);
    let rt = runtime_with(&dir.path().join("home"), vars);
    let store = store(&rt);
    let wt = Worktrees::new(WorktreeDeps {
        store: Arc::clone(&store),
        workspace: ws.clone(),
        worktrees_dir: dir.path().join("home/worktrees"),
        git_env: None,
        on_removed: None,
        integration: None,
    });
    let problems = Arc::new(Mutex::new(Vec::new()));
    let p2 = Arc::clone(&problems);
    wt.set_on_merge_problem(Arc::new(move |p| p2.lock().unwrap().push(p.clone())));
    Fx {
        tmp: dir,
        rt,
        store,
        wt,
        problems,
    }
}

#[tokio::test]
async fn state_sees_an_append_to_a_dirty_file_beside_an_unhashable_path() {
    let f = fx();
    let t = create(&f.store, json!({"title": "t"}));
    let w = f.wt.ensure(&t.id).await.unwrap();
    let p = Path::new(&w.path);
    std::fs::write(p.join("README.md"), "hello\nwip\n").unwrap();
    // git hash-object refuses a link to a directory.
    std::os::unix::fs::symlink(std::env::temp_dir(), p.join("leak")).unwrap();
    let before = f.wt.state(p).await;
    std::fs::write(p.join("README.md"), "hello\nwip\nverifier\n").unwrap();
    assert_ne!(f.wt.state(p).await, before);
}

#[tokio::test]
async fn ensure_creates_once_and_records() {
    let f = fx();
    let root = create(&f.store, json!({"title": "root"}));
    let a = f.wt.ensure(&root.id).await.unwrap();
    assert!(a.created);
    assert_eq!(a.branch, format!("quoll/root-{}", &root.id[30..]));
    assert!(Path::new(&a.path).join("README.md").exists());
    let b = f.wt.ensure(&root.id).await.unwrap();
    assert!(!b.created);
    assert_eq!(a.path, b.path);
    let rec = f
        .store
        .query(|c| c.worktree_for_task(&root.id))
        .unwrap()
        .unwrap();
    assert_eq!(rec.base_sha, a.base_sha);
    // Two at once: one `worktree add`.
    let child = create(&f.store, json!({"title": "c", "parentId": root.id}));
    let (x, y) = tokio::join!(f.wt.ensure(&child.id), f.wt.ensure(&child.id));
    assert_ne!(x.unwrap().created, y.unwrap().created);
}

#[tokio::test]
async fn a_new_worktree_keeps_caches_out_of_git_add_all() {
    let f = fx();
    let t = create(&f.store, json!({"title": "py"}));
    let w = f.wt.ensure(&t.id).await.unwrap();
    let p = Path::new(&w.path);
    std::fs::create_dir(p.join("__pycache__")).unwrap();
    std::fs::write(p.join("__pycache__/m.cpython-312.pyc"), "x").unwrap();
    std::fs::write(p.join("m.py"), "x = 1\n").unwrap();
    sh_git(p, &["add", "-A"]);
    let staged = sh_git(p, &["diff", "--cached", "--name-only"]);
    assert_eq!(staged.trim(), "m.py");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn tasks_started_together_each_get_a_worktree() {
    // A batch the scheduler dispatches at once: each task's `worktree add` must not trip over the
    // admin directory another one is still writing (CI: `failed to read …/commondir`).
    let f = fx();
    let tasks: Vec<Task> = (0..12)
        .map(|i| create(&f.store, json!({"title": format!("t{i}")})))
        .collect();
    let all = futures_util::future::join_all(tasks.iter().map(|t| f.wt.ensure(&t.id))).await;
    for (t, r) in tasks.iter().zip(all) {
        let w = r.unwrap_or_else(|e| panic!("{}: {}", t.id, e.body.message));
        assert!(Path::new(&w.path).join("README.md").exists());
    }
}

#[tokio::test]
async fn subtask_starts_with_finished_siblings_merged() {
    let f = fx();
    let root = create(&f.store, json!({"title": "root"}));
    let a = create(&f.store, json!({"title": "a", "parentId": root.id}));
    let wa = f.wt.ensure(&a.id).await.unwrap();
    commit_file(Path::new(&wa.path), "a.txt", "a\n");
    assert_eq!(f.wt.scan_commits(&a.id, None).await.unwrap(), 1);
    set_intent(&f.store, &a.id, TaskIntent::Done);
    let b = create(&f.store, json!({"title": "b", "parentId": root.id}));
    let wb = f.wt.ensure(&b.id).await.unwrap();
    assert!(
        Path::new(&wb.path).join("a.txt").exists(),
        "b starts with a's work"
    );
    let rec = f
        .store
        .query(|c| c.worktree_for_task(&a.id))
        .unwrap()
        .unwrap();
    assert!(rec.merged_sha.is_some());
}

#[tokio::test]
async fn conflict_is_aborted_and_reported_once() {
    let f = fx();
    let root = create(&f.store, json!({"title": "root"}));
    let wr = f.wt.ensure(&root.id).await.unwrap();
    let a = create(&f.store, json!({"title": "a", "parentId": root.id}));
    let wa = f.wt.ensure(&a.id).await.unwrap();
    commit_file(Path::new(&wa.path), "README.md", "from a\n");
    commit_file(Path::new(&wr.path), "README.md", "from root\n");
    set_intent(&f.store, &a.id, TaskIntent::Done);
    let p = f.wt.integrate(&root.id).await.unwrap();
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].conflicts, ["README.md"]);
    assert_eq!(
        f.wt.state(Path::new(&wr.path))
            .await
            .unwrap()
            .lines()
            .count(),
        1,
        "merge aborted"
    );
    f.wt.integrate(&root.id).await.unwrap();
    assert_eq!(
        f.problems.lock().unwrap().len(),
        1,
        "same heads: reported once"
    );
}

#[tokio::test]
async fn direct_mode_cuts_from_default_branch() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    init_repo(&ws);
    let rt = runtime_at(&dir.path().join("home"));
    // Without an origin there are no PRs, and the tree lands as a whole.
    let url = "https://github.com/acme/app.git";
    sh_git(&ws, &["remote", "add", "origin", url]);
    let store = store(&rt);
    let wt = Worktrees::new(WorktreeDeps {
        store: Arc::clone(&store),
        workspace: ws.clone(),
        worktrees_dir: dir.path().join("home/worktrees"),
        git_env: None,
        on_removed: None,
        integration: Some(Arc::new(|| IntegrationMode::Direct)),
    });
    let root = create(&store, json!({"title": "root"}));
    let wr = wt.ensure(&root.id).await.unwrap();
    commit_file(Path::new(&wr.path), "r.txt", "r\n");
    let c = create(&store, json!({"title": "c", "parentId": root.id}));
    let wc = wt.ensure(&c.id).await.unwrap();
    assert!(!Path::new(&wc.path).join("r.txt").exists());
    assert_eq!(wc.base_sha, sh_git(&ws, &["rev-parse", "main"]));
}

#[tokio::test]
async fn inspect_dirty_merged_and_orphans() {
    let f = fx();
    let root = create(&f.store, json!({"title": "root"}));
    let w = f.wt.ensure(&root.id).await.unwrap();
    std::fs::write(Path::new(&w.path).join("x.txt"), "x").unwrap();
    let s = f.wt.inspect(&root.id).await.unwrap();
    assert_eq!(s.live.len(), 1);
    assert_eq!(s.dirty[0].files, ["x.txt"]);
    assert_eq!(
        s.merged,
        std::slice::from_ref(&w.branch),
        "no commits yet: main contains it"
    );
    let e = Worktrees::refuse_dirty(&s, false).unwrap_err();
    assert_eq!(e.code(), ErrorCode::Forbidden);
    assert!(Worktrees::refuse_dirty(&s, true).is_ok());
    assert_eq!(f.wt.remove_subtree(&s).await.unwrap(), 1);
    assert!(!Path::new(&w.path).exists());
    // A stray directory is an orphan; a no-repo tree's dir is not.
    let stray = f.wt.path_for("t_stray");
    std::fs::create_dir_all(&stray).unwrap();
    let plain = create(&f.store, json!({"title": "notes", "noRepo": true}));
    let place = f.wt.place(&plain.id).await.unwrap();
    assert!(matches!(place, TaskPlace::Plain { .. }));
    assert_eq!(f.wt.orphans().unwrap(), std::slice::from_ref(&stray));
    assert!(f.wt.remove_orphan(Path::new(&stray)).await.unwrap());
    assert!(f.wt.orphans().unwrap().is_empty());
    assert!(f.wt.ensure(&plain.id).await.is_err());
}

/// After an older backup was put back, a worktree of a task it does not know was removed with its
/// uncommitted files (exploratory LD70, 12/24).
#[tokio::test]
async fn an_orphan_leaves_its_uncommitted_files_on_a_branch() {
    let f = fx();
    let known = create(&f.store, json!({"title": "known"}));
    f.wt.ensure(&known.id).await.unwrap();
    let stray = f.wt.path_for("t_later");
    let ws = f.wt.workspace().to_path_buf();
    sh_git(
        &ws,
        &["worktree", "add", "-q", "-b", "captain/t_later", &stray],
    );
    std::fs::write(Path::new(&stray).join("x.txt"), "work").unwrap();
    assert_eq!(f.wt.uncommitted_in(Path::new(&stray)).await, 1);
    assert!(f.wt.remove_orphan(Path::new(&stray)).await.unwrap());
    assert!(!Path::new(&stray).exists());
    let names = sh_git(
        &ws,
        &["branch", "--list", "--format=%(refname:short)", "*-saved-*"],
    );
    assert_eq!(sh_git(&ws, &["show", &format!("{names}:x.txt")]), "work");
}

#[tokio::test]
async fn require_repo_names_the_fix() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    init_repo(&ws.join("app"));
    init_repo(&ws.join("acme/api"));
    // A `.git` that git does not accept is not a repository.
    std::fs::create_dir_all(ws.join("acme/broken/.git")).unwrap();
    let rt = runtime_at(&dir.path().join("home"));
    let store = store(&rt);
    let wt = Worktrees::new(WorktreeDeps {
        store: Arc::clone(&store),
        workspace: ws.clone(),
        worktrees_dir: dir.path().join("home/worktrees"),
        git_env: None,
        on_removed: None,
        integration: None,
    });
    let r = wt.repos().await.unwrap();
    assert!(!r.workspace_is_repo);
    assert_eq!(r.repos, ["acme/api", "app"]);
    // Every name listed is one `--repo` takes.
    let nested = wt.resolve_repo(Some("acme/api")).await.unwrap();
    assert!(nested.ends_with("ws/acme/api"));
    let e = wt
        .require_repo(RepoOf::New {
            title: "x",
            repo: None,
            no_repo: false,
        })
        .await
        .unwrap_err();
    assert!(
        e.body
            .message
            .starts_with("\"x\" has no repository to run in")
    );
    assert!(e.body.hint.unwrap().contains("--repo"));
    wt.require_repo(RepoOf::New {
        title: "x",
        repo: Some("app"),
        no_repo: false,
    })
    .await
    .unwrap();
    let t = create(&store, json!({"title": "y", "phase": "draft"}));
    let e = wt.require_repo(RepoOf::Task(&t.id)).await.unwrap_err();
    assert!(
        e.body
            .hint
            .unwrap()
            .contains(&format!("capi task set {}", t.id))
    );
}

#[test]
fn helpers() {
    assert_eq!(percent_decode("/a%20b"), "/a b");
    assert_eq!(branch_target(Some("/r"), "captain/t_1"), "/r::captain/t_1");
    assert!(is_sha(&"a".repeat(40)));
    assert!(!is_sha("abc"));
    assert_eq!(status_path("R  a -> b"), None);
    assert_eq!(status_path("?? x y"), Some("x y"));
}

#[tokio::test]
async fn a_taken_admin_name_is_refused() {
    let f = fx();
    let t = create(&f.store, json!({"title": "t"}));
    // An agent made the directory git would register the next worktree under.
    let admin = f.wt.workspace().join(".git/worktrees").join(&t.id);
    std::fs::create_dir_all(&admin).unwrap();
    // Pointing at a file that exists, so the registration is not a dead one.
    let readme = f.wt.workspace().join("README.md");
    std::fs::write(admin.join("gitdir"), format!("{}\n", readme.display())).unwrap();
    let err = f.wt.ensure(&t.id).await.unwrap_err();
    assert_eq!(err.code(), ErrorCode::Conflict, "{err:?}");
    assert!(!Path::new(&f.wt.path_for(&t.id)).exists());
}

#[tokio::test]
async fn git_refuses_a_task_directory_without_a_row() {
    let f = fx();
    let stray = f.wt.path_for("stray");
    std::fs::create_dir_all(&stray).unwrap();
    let r = f.wt.raw(Path::new(&stray), &["status"]).await;
    assert_eq!(r.code, crate::domains::git::cmd::REFUSED);
}

#[tokio::test]
async fn orphans_skip_links() {
    let f = fx();
    let t = create(&f.store, json!({"title": "t"}));
    f.wt.ensure(&t.id).await.unwrap();
    let outside = f.tmp.path().join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keep"), "x").unwrap();
    let link = f.wt.path_for("link");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    std::fs::write(f.wt.path_for("file"), "x").unwrap();
    assert!(f.wt.orphans().unwrap().is_empty());
    assert!(!f.wt.remove_orphan(Path::new(&link)).await.unwrap());
    assert!(outside.join("keep").exists());
}

#[tokio::test]
async fn merges_and_language_follow_the_repository_not_the_title() {
    let f = fx();
    let ws = f.wt.workspace().to_path_buf();
    for n in 0..5 {
        commit_file(&ws, &format!("f{n}.txt"), "x\n");
    }
    let root = create(&f.store, json!({"title": "根任务"}));
    let a = create(
        &f.store,
        json!({"title": "解析复合时长", "parentId": root.id}),
    );
    let wa = f.wt.ensure(&a.id).await.unwrap();
    assert_eq!(
        f.wt.repo_writes(&a.id).await,
        Some(super::RepoWrites::NoChinese)
    );
    // The same history with a Chinese README on the default branch, whatever the task's branch has.
    commit_file(&ws, "README.md", "# 小工具\n\n统计每天的时间。\n");
    assert_eq!(
        f.wt.repo_writes(&a.id).await,
        Some(super::RepoWrites::ChineseDocs)
    );
    std::fs::write(
        Path::new(&wa.path).join("a.ts"),
        "// 复合时长\nconst a = 1;\n",
    )
    .unwrap();
    sh_git(Path::new(&wa.path), &["add", "."]);
    sh_git(
        Path::new(&wa.path),
        &["commit", "-q", "-m", "feat: 新增解析"],
    );
    let found =
        f.wt.chinese_added(Path::new(&wa.path), &wa.base_sha, 10)
            .await;
    assert_eq!(found.len(), 2, "{found:?}");
    assert!(found[0].starts_with("commit ") && found[1] == "a.ts: // 复合时长");
    set_intent(&f.store, &a.id, TaskIntent::Done);
    assert!(f.wt.integrate(&root.id).await.unwrap().is_empty());
    let wr = f.wt.ensure(&root.id).await.unwrap();
    let msg = sh_git(Path::new(&wr.path), &["log", "-1", "--format=%B"]);
    assert!(msg.starts_with(&format!("Merge {}\n", wa.branch)), "{msg}");
    assert!(!msg.contains("解析复合时长"), "{msg}");
}

#[tokio::test]
async fn a_new_worktree_gets_the_persons_setup_and_ignored_hooks() {
    let f = fx();
    let ws = f.wt.workspace().to_path_buf();
    // husky 9: hooksPath in the local config, `.husky/_` made by its install script, ignored.
    std::fs::create_dir_all(ws.join(".husky/_")).unwrap();
    std::fs::write(ws.join(".husky/_/.gitignore"), "*\n").unwrap();
    std::fs::write(ws.join(".husky/_/pre-commit"), "#!/bin/sh\n").unwrap();
    sh_git(&ws, &["config", "core.hooksPath", ".husky/_"]);
    f.wt.set_setup(Arc::new(|_| SetupPlan {
        commands: Some(vec!["echo ok > setup-ran".into()]),
        auto: true,
    }));
    let t = create(&f.store, json!({"title": "t"}));
    let w = f.wt.ensure(&t.id).await.unwrap();
    let p = Path::new(&w.path);
    assert!(p.join(".husky/_/pre-commit").is_file());
    assert!(p.join("setup-ran").is_file());
    let notes = f
        .store
        .query(|c| {
            c.task_history(&captain_core::domains::tasks::HistoryParams {
                id: t.id.clone(),
                limit: Some(20),
                cursor: None,
            })
        })
        .unwrap();
    let text: Vec<String> = notes.items.into_iter().map(|i| i.text).collect();
    assert!(
        text.iter()
            .any(|t| t.contains("Worktree setup: copied 2 hook files")
                && t.contains("`echo ok > setup-ran`")),
        "{text:?}"
    );
}

#[tokio::test]
async fn no_install_when_an_agent_changed_what_steers_it() {
    let f = fx();
    let root = create(&f.store, json!({"title": "root"}));
    let a = create(&f.store, json!({"title": "a", "parentId": root.id}));
    let wa = f.wt.ensure(&a.id).await.unwrap();
    commit_file(Path::new(&wa.path), "package.json", "{}\n");
    commit_file(Path::new(&wa.path), "package-lock.json", "{}\n");
    set_intent(&f.store, &a.id, TaskIntent::Done);
    let b = create(&f.store, json!({"title": "b", "parentId": root.id}));
    let wb = f.wt.ensure(&b.id).await.unwrap();
    assert!(Path::new(&wb.path).join("package.json").exists());
    assert!(!Path::new(&wb.path).join("node_modules").exists());
    let text = f
        .store
        .query(|c| {
            c.task_history(&captain_core::domains::tasks::HistoryParams {
                id: b.id.clone(),
                limit: Some(20),
                cursor: None,
            })
        })
        .unwrap()
        .items
        .into_iter()
        .map(|i| i.text)
        .collect::<Vec<_>>();
    assert!(
        text.iter()
            .any(|t| t.contains("differs from the default branch")),
        "{text:?}"
    );
}

#[tokio::test]
async fn what_others_merged_since_is_no_change_of_the_trees_setup() {
    let f = fx();
    let ws = f.wt.workspace().to_path_buf();
    let steered = async |base: &str| f.wt.steered_by_tree(&ws, base).await.unwrap();
    commit_file(&ws, "package.json", "{}\n");
    let start = sh_git(&ws, &["rev-parse", "HEAD"]);
    commit_file(&ws, "package.json", "{\"private\": true}\n");
    assert_eq!(steered(start.trim()).await, None, "main went on");

    // Merged on GitHub, while the person has a commit of their own on main.
    let theirs = sh_git(&ws, &["rev-parse", "HEAD"]);
    sh_git(
        &ws,
        &["update-ref", "refs/remotes/origin/main", theirs.trim()],
    );
    sh_git(&ws, &["reset", "-q", "--hard", start.trim()]);
    commit_file(&ws, "mine.txt", "x\n");
    assert_eq!(steered(theirs.trim()).await, None, "origin has it");

    let t = create(&f.store, json!({"title": "t"}));
    let w = f.wt.ensure(&t.id).await.unwrap();
    commit_file(Path::new(&w.path), ".npmrc", "x=1\n");
    let tip = sh_git(Path::new(&w.path), &["rev-parse", "HEAD"]);
    assert_eq!(steered(tip.trim()).await.as_deref(), Some(".npmrc"));
}

/// Exploratory MR40 (12/23): made by a newer git, it was "not a git repository".
#[tokio::test]
async fn a_repository_git_refuses_is_named_with_gits_reason() {
    let f = fx();
    let repo = f.tmp.path().join("newer");
    init_repo(&repo);
    sh_git(&repo, &["config", "core.repositoryformatversion", "1"]);
    sh_git(&repo, &["config", "extensions.fromTheFuture", "true"]);
    let said = f.wt.resolve_repo(repo.to_str()).await.unwrap_err();
    assert!(said.to_string().contains("fromthefuture"), "{said}");
    let none = f.tmp.path().join("none");
    std::fs::create_dir(&none).unwrap();
    let said = f.wt.resolve_repo(none.to_str()).await.unwrap_err();
    assert!(
        said.to_string().contains("is not a git repository"),
        "{said}"
    );
}

#[tokio::test]
async fn a_tree_stays_in_its_repository_when_the_workspace_changes() {
    let dir = tempfile::tempdir().unwrap();
    let rt = runtime_at(&dir.path().join("home"));
    let store = store(&rt);
    let at = |ws: &str| {
        Worktrees::new(WorktreeDeps {
            store: Arc::clone(&store),
            workspace: dir.path().join(ws),
            worktrees_dir: dir.path().join("home/worktrees"),
            git_env: None,
            on_removed: None,
            integration: None,
        })
    };
    let (old, new) = (dir.path().join("old/app"), dir.path().join("new/app"));
    init_repo(&old);
    init_repo(&new);
    let root = create(&store, json!({"title": "x", "repo": "app"}));
    let kid = |t: &str| create(&store, json!({"title": t, "parentId": root.id}));
    let (first, second) = (kid("a"), kid("b"));
    let fresh = create(&store, json!({"title": "y", "repo": "app"}));
    at("old").ensure(&first.id).await.unwrap();

    let wt = at("new");
    wt.require_repo(RepoOf::Task(&second.id)).await.unwrap();
    wt.ensure(&second.id).await.unwrap();
    let repo = |id: String| {
        let wt = Arc::clone(&wt);
        async move { wt.repo_for(Some(&id)).await }
    };
    assert!(repo(second.id).await.unwrap().ends_with("old/app"));
    assert!(repo(fresh.id).await.unwrap().ends_with("new/app"));

    // Gone: the one of the same name is not taken for it.
    std::fs::rename(&old, dir.path().join("old/moved")).unwrap();
    let e = repo(kid("c").id).await.unwrap_err();
    assert!(
        e.body.message.contains("old/app, which is not there"),
        "{e}"
    );
}
