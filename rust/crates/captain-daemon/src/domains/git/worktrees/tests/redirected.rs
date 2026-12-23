//! Links in a worktree that an agent pointed somewhere else are never followed.

use super::*;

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
    f.wt.state(wt).await.unwrap();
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
