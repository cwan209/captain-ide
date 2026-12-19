use std::path::Path;

use serde_json::json;

use super::state::{is_sha, status_path};
use super::*;
use crate::testkit::{commit_file, create, init_repo, runtime_at, set_intent, sh_git, store};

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

struct Fx {
    tmp: tempfile::TempDir,
    store: Arc<Store>,
    wt: Arc<Worktrees>,
    problems: Arc<Mutex<Vec<MergeProblem>>>,
}

fn fx() -> Fx {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    init_repo(&ws);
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
    let problems = Arc::new(Mutex::new(Vec::new()));
    let p2 = Arc::clone(&problems);
    wt.set_on_merge_problem(Arc::new(move |p| p2.lock().unwrap().push(p.clone())));
    Fx {
        tmp: dir,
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
    assert_eq!(a.branch, format!("captain/{}", root.id));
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
        f.wt.state(Path::new(&wr.path)).await.lines().count(),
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
async fn restore_undoes_only_what_was_clean() {
    let f = fx();
    let root = create(&f.store, json!({"title": "root"}));
    let w = f.wt.ensure(&root.id).await.unwrap();
    let p = Path::new(&w.path);
    std::fs::write(p.join("wip.txt"), "worker's\n").unwrap();
    let place = f.wt.place(&root.id).await.unwrap();
    let before = f.wt.state_of(&place).await;
    std::fs::write(p.join("README.md"), "verifier wrote\n").unwrap();
    std::fs::write(p.join("junk.txt"), "x").unwrap();
    assert!(f.wt.restore(&place, &before).await);
    assert_eq!(
        std::fs::read_to_string(p.join("README.md")).unwrap(),
        "hello\n"
    );
    assert!(p.join("wip.txt").exists() && !p.join("junk.txt").exists());
    // #177: an already-dirty file edited again is noticed and left alone.
    let before = f.wt.state_of(&place).await;
    std::fs::write(p.join("wip.txt"), "worker's\nmore\n").unwrap();
    assert_ne!(f.wt.state_of(&place).await, before);
    assert!(!f.wt.restore(&place, &before).await);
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
    assert_eq!(f.wt.remove_subtree(&s, true).await.unwrap(), 1);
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

#[tokio::test]
async fn require_repo_names_the_fix() {
    let dir = tempfile::tempdir().unwrap();
    let ws = dir.path().join("ws");
    init_repo(&ws.join("app"));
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
    let r = wt.repos().await;
    assert!(!r.workspace_is_repo);
    assert_eq!(r.repos, ["app"]);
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

/// A git directory an agent could make: a copy of the real one whose config signs commits
/// and smudges every file with scripts that leave `marker`.
fn evil_gitdir(common: &Path, at: &Path, marker: &Path) {
    let ok = std::process::Command::new("cp")
        .arg("-R")
        .arg(common)
        .arg(at)
        .status()
        .unwrap()
        .success();
    assert!(ok);
    let script = at.with_extension("sh");
    std::fs::write(
        &script,
        format!("#!/bin/sh\ntouch {}\ncat\n", marker.display()),
    )
    .unwrap();
    std::fs::set_permissions(&script, std::os::unix::fs::PermissionsExt::from_mode(0o755)).unwrap();
    let cfg = at.join("config");
    let cfg = cfg.to_str().unwrap();
    let s = script.to_str().unwrap();
    for (k, v) in [
        ("commit.gpgsign", "true"),
        ("gpg.format", "openpgp"),
        ("gpg.program", s),
        ("filter.evil.smudge", s),
        ("filter.evil.clean", s),
        ("core.editor", s),
    ] {
        sh_git(at, &["config", "--file", cfg, k, v]);
    }
    std::fs::create_dir_all(at.join("info")).unwrap();
    std::fs::write(at.join("info/attributes"), "* filter=evil\n").unwrap();
}

/// Plain git in `dir`, as an agent or a careless caller would run it, leaves `marker`: the
/// redirection is real, so a test that sees no marker from the daemon means something.
fn redirection_works(dir: &Path, marker: &Path) {
    let mut cmd = std::process::Command::new("git");
    for (k, _) in std::env::vars_os() {
        if k.to_string_lossy().starts_with("GIT_") {
            cmd.env_remove(k);
        }
    }
    let _ = cmd
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "commit-tree",
            "-S",
            "-m",
            "probe",
            "HEAD^{tree}",
        ])
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(marker.exists(), "unpinned git did not use the fake gitdir");
    std::fs::remove_file(marker).unwrap();
}

/// A finished subtask on `root`'s branch, ready to be merged; returns the parent worktree.
async fn ready_to_merge(f: &Fx) -> (Task, Task, EnsuredWorktree) {
    let root = create(&f.store, json!({"title": "root"}));
    let wr = f.wt.ensure(&root.id).await.unwrap();
    let a = create(&f.store, json!({"title": "a", "parentId": root.id}));
    let wa = f.wt.ensure(&a.id).await.unwrap();
    commit_file(Path::new(&wa.path), "a.txt", "a\n");
    set_intent(&f.store, &a.id, TaskIntent::Done);
    (root, a, wr)
}

async fn assert_merged_without(f: &Fx, root: &Task, a: &Task, marker: &Path) {
    let problems = f.wt.integrate(&root.id).await.unwrap();
    assert!(problems.is_empty(), "{problems:?}");
    let rec = f
        .store
        .query(|c| c.worktree_for_task(&a.id))
        .unwrap()
        .unwrap();
    assert!(rec.merged_sha.is_some(), "the subtask was merged");
    assert!(!marker.exists(), "the fake gitdir's config ran");
}

#[tokio::test]
async fn a_redirected_gitfile_is_never_read() {
    let f = fx();
    let (root, a, wr) = ready_to_merge(&f).await;
    let common = f.wt.workspace().join(".git");
    let evil = f.tmp.path().join("evil");
    let marker = f.tmp.path().join("pwned");
    evil_gitdir(&common, &evil, &marker);
    let wt = Path::new(&wr.path);
    std::fs::write(wt.join(".git"), format!("gitdir: {}\n", evil.display())).unwrap();
    redirection_works(wt, &marker);
    // The next run's sandbox gets the real common directory, not the agent's choice.
    let got = f.wt.common_dir(wt).await.unwrap();
    assert!(same_path(Path::new(&got), &common), "{got}");
    assert!(f.wt.is_worktree(wt).await);
    f.wt.state(wt).await;
    assert_merged_without(&f, &root, &a, &marker).await;
}

#[tokio::test]
async fn a_redirected_commondir_is_never_read() {
    let f = fx();
    let (root, a, wr) = ready_to_merge(&f).await;
    let common = f.wt.workspace().join(".git");
    let evil = f.tmp.path().join("evil");
    let marker = f.tmp.path().join("pwned");
    evil_gitdir(&common, &evil, &marker);
    let wt = Path::new(&wr.path);
    let admin = common.join("worktrees").join(&root.id);
    std::fs::write(admin.join("commondir"), format!("{}\n", evil.display())).unwrap();
    redirection_works(wt, &marker);
    // The main repository's own git directory takes a commondir file too.
    std::fs::write(common.join("commondir"), format!("{}\n", evil.display())).unwrap();
    redirection_works(f.wt.workspace(), &marker);
    assert_merged_without(&f, &root, &a, &marker).await;
    // A new worktree checks files out from the repository's own config.
    let b = create(&f.store, json!({"title": "b"}));
    f.wt.ensure(&b.id).await.unwrap();
    assert!(!marker.exists(), "the fake gitdir's smudge filter ran");
    std::fs::remove_file(common.join("commondir")).unwrap();
}

#[tokio::test]
async fn a_taken_admin_name_is_refused() {
    let f = fx();
    let t = create(&f.store, json!({"title": "t"}));
    // An agent made the directory git would register the next worktree under.
    let admin = f.wt.workspace().join(".git/worktrees").join(&t.id);
    std::fs::create_dir_all(&admin).unwrap();
    // Pointing at a file that exists, so `worktree prune` keeps it.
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
