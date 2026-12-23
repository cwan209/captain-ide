use std::path::Path;

use captain_core::Task;
use serde_json::json;

use super::super::EnsuredWorktree;
use super::super::tests::{Fx, fx};
use crate::testkit::{commit_file, create, init_repo, sh_git};

/// Archives the way `task.archive` does, without the task row.
async fn archive(f: &Fx, t: &Task) {
    let state = f.wt.inspect(&t.id).await.unwrap();
    f.wt.save_dirty(&state, false).await.unwrap();
    f.wt.remove_subtree(&state).await.unwrap();
}

async fn task(f: &Fx) -> (Task, EnsuredWorktree) {
    let t = create(&f.store, json!({"title": "t"}));
    let w = f.wt.ensure(&t.id).await.unwrap();
    (t, w)
}

#[tokio::test]
async fn every_kind_of_change_comes_back_uncommitted() {
    use std::os::unix::fs::PermissionsExt as _;
    let f = fx();
    let (t, w) = task(&f).await;
    let p = Path::new(&w.path);
    commit_file(p, "gone.txt", "bye");
    commit_file(p, "staged.txt", "one\n");
    std::fs::write(p.join("README.md"), "changed\r\n").unwrap();
    std::fs::remove_file(p.join("gone.txt")).unwrap();
    std::fs::write(p.join("staged.txt"), "two\n").unwrap();
    sh_git(p, &["add", "staged.txt"]);
    std::fs::create_dir_all(p.join("新 dir")).unwrap();
    std::fs::write(p.join("新 dir/[a] b.bin"), [0_u8, 159, 146, 150]).unwrap();
    std::fs::write(p.join("run.sh"), "#!/bin/sh\n").unwrap();
    std::fs::set_permissions(p.join("run.sh"), std::fs::Permissions::from_mode(0o755)).unwrap();
    std::fs::create_dir_all(p.join("__pycache__")).unwrap();
    std::fs::write(p.join("__pycache__/x.pyc"), "junk").unwrap();
    let head = sh_git(p, &["rev-parse", "HEAD"]);

    archive(&f, &t).await;
    assert!(!p.exists());
    let state = f.wt.inspect(&t.id).await.unwrap();
    assert_eq!(state.saved.len(), 1);
    let names = [
        "README.md",
        "gone.txt",
        "run.sh",
        "staged.txt",
        "新 dir/[a] b.bin",
    ];
    assert_eq!(state.saved[0].files, names);

    assert!(f.wt.ensure(&t.id).await.unwrap().created);
    assert_eq!(sh_git(p, &["rev-parse", "HEAD"]), head, "nothing committed");
    assert_eq!(std::fs::read(p.join("README.md")).unwrap(), b"changed\r\n");
    assert!(!p.join("gone.txt").exists());
    assert_eq!(
        std::fs::read_to_string(p.join("staged.txt")).unwrap(),
        "two\n"
    );
    assert_eq!(
        std::fs::read(p.join("新 dir/[a] b.bin")).unwrap(),
        [0_u8, 159, 146, 150]
    );
    let mode = std::fs::metadata(p.join("run.sh"))
        .unwrap()
        .permissions()
        .mode();
    assert_eq!(mode & 0o111, 0o111);
    assert!(!p.join("__pycache__").exists());
    let mut dirty = f.wt.dirty_files(p).await.unwrap();
    dirty.sort();
    assert_eq!(dirty, names);
    let changed = |c: &captain_core::Core| c.count_events_by("task.commits_changed", "system");
    assert_eq!(f.wt.store().query(changed).unwrap(), 1);
    assert!(sh_git(p, &["diff", "--cached", "--name-only"]).is_empty());
    assert!(!f.wt.has_saved(&t.id).await.unwrap(), "the ref goes");
}

#[tokio::test]
async fn a_check_changes_nothing() {
    let f = fx();
    let (t, w) = task(&f).await;
    let p = Path::new(&w.path);
    std::fs::write(p.join("new.txt"), "x").unwrap();
    let before = f.wt.state(p).await;
    let state = f.wt.inspect(&t.id).await.unwrap();
    assert!(f.wt.save_dirty(&state, true).await.unwrap().is_empty());
    assert_eq!(f.wt.state(p).await, before);
    // A refused archive takes its refs back.
    let saved = f.wt.save_dirty(&state, false).await.unwrap();
    assert_eq!(f.wt.state(p).await, before, "the index is untouched too");
    f.wt.unsave(&saved).await;
    assert!(!f.wt.has_saved(&t.id).await.unwrap());
}

#[tokio::test]
async fn a_repository_inside_the_worktree_is_refused() {
    let f = fx();
    let (t, w) = task(&f).await;
    let p = Path::new(&w.path);
    init_repo(&p.join("vendored"));
    let state = f.wt.inspect(&t.id).await.unwrap();
    let e = f.wt.save_dirty(&state, false).await.unwrap_err();
    assert_eq!(e.body.data.unwrap()["dirtyWorktrees"][0]["taskId"], t.id);
    assert!(p.join("vendored/README.md").exists());
}

#[tokio::test]
async fn work_that_no_longer_fits_goes_to_a_branch() {
    let f = fx();
    let (t, w) = task(&f).await;
    let p = Path::new(&w.path);
    std::fs::write(p.join("wip.txt"), "x").unwrap();
    archive(&f, &t).await;
    // The person moved the branch on while the task was archived.
    let ws = f.tmp.path().join("ws");
    sh_git(&ws, &["checkout", "-q", &w.branch]);
    commit_file(&ws, "later.txt", "y");
    sh_git(&ws, &["checkout", "-q", "main"]);
    f.wt.ensure(&t.id).await.unwrap();
    assert!(!p.join("wip.txt").exists());
    let pattern = format!("{}-saved-*", w.branch);
    let branch = sh_git(
        &ws,
        &["branch", "--list", "--format=%(refname:short)", &pattern],
    );
    assert_eq!(sh_git(&ws, &["show", &format!("{branch}:wip.txt")]), "x");
    assert!(!f.wt.has_saved(&t.id).await.unwrap());
}

/// The daemon was killed after git had made the worktree again and before the work was in it.
#[tokio::test]
async fn work_comes_back_into_a_worktree_whose_making_was_cut_off() {
    let f = fx();
    let (t, w) = task(&f).await;
    let p = Path::new(&w.path);
    commit_file(p, ".gitignore", ".env\n");
    std::fs::write(p.join("new.txt"), "work\n").unwrap();
    std::fs::write(p.join(".env"), "KEY=1\n").unwrap();
    archive(&f, &t).await;

    let notes = f.wt.in_progress_dir();
    std::fs::create_dir_all(&notes).unwrap();
    std::fs::write(notes.join(format!("worktree-{}", t.id)), "").unwrap();
    let r = f.wt.record_of(&t.id).unwrap().unwrap();
    sh_git(
        Path::new(&r.repo),
        &["worktree", "add", "-q", &w.path, &w.branch],
    );
    let again = captain_core::domains::worktrees::RecordWorktreeParams {
        task_id: t.id.clone(),
        repo: r.repo,
        path: w.path.clone(),
        branch: w.branch.clone(),
        base_sha: w.base_sha.clone(),
    };
    f.wt.store()
        .command_as("system", |c, ctx| c.worktree_record(ctx, &again))
        .unwrap();
    // Archived once more before anything ran in it: what is kept stays.
    let state = f.wt.inspect(&t.id).await.unwrap();
    f.wt.save_dirty(&state, false).await.unwrap();
    assert!(f.wt.has_ignored(&t.id));

    f.wt.ensure(&t.id).await.unwrap();
    let read = |n: &str| std::fs::read_to_string(p.join(n)).unwrap();
    assert_eq!(read("new.txt"), "work\n");
    assert_eq!(read(".env"), "KEY=1\n");
    assert!(!f.wt.has_saved(&t.id).await.unwrap());
}
