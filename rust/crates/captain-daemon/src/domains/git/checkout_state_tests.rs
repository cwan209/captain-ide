use std::path::PathBuf;
use std::sync::Arc;

use super::*;
use crate::domains::git::land::{Landing, land, ready};
use crate::domains::git::worktrees::{WorktreeDeps, Worktrees};
use crate::testkit::{commit_file, init_repo, runtime_at, sh_git, store};

struct Setup {
    _dir: tempfile::TempDir,
    ws: PathBuf,
    lib: PathBuf,
    wt: Arc<Worktrees>,
}

/// A repository with the submodule `vendor/lib`, checked out on main.
fn setup() -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let (ws, lib) = (root.join("ws"), root.join("lib"));
    init_repo(&lib);
    commit_file(&lib, "lib.txt", "one\n");
    init_repo(&ws);
    // Git refuses local submodules unless told otherwise; a real one is on a server.
    sh_git(&ws, &["config", "protocol.file.allow", "always"]);
    sh_git(
        &ws,
        &[
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            "-q",
            lib.to_str().unwrap(),
            "vendor/lib",
        ],
    );
    let inside = ws.join("vendor/lib");
    sh_git(&inside, &["config", "protocol.file.allow", "always"]);
    sh_git(&ws, &["commit", "-q", "-m", "lib"]);
    let rt = runtime_at(&root.join("home"));
    let wt = Worktrees::new(WorktreeDeps {
        store: store(&rt),
        workspace: ws.clone(),
        worktrees_dir: root.join("home/worktrees"),
        git_env: None,
        on_removed: None,
        integration: None,
    });
    Setup {
        _dir: dir,
        ws,
        lib,
        wt,
    }
}

impl Setup {
    /// A branch where the submodule is at a new commit, which main's checkout does not have yet.
    fn bump(&self) -> String {
        commit_file(&self.lib, "lib.txt", "two\n");
        let new = sh_git(&self.lib, &["rev-parse", "HEAD"]);
        sh_git(&self.ws, &["checkout", "-q", "-b", "captain/t"]);
        let link = format!("160000,{new},vendor/lib");
        sh_git(&self.ws, &["update-index", "--cacheinfo", &link]);
        sh_git(&self.ws, &["commit", "-q", "-m", "newer lib"]);
        sh_git(&self.ws, &["checkout", "-q", "main"]);
        sh_git(&self.ws, &["rev-parse", "captain/t"])
    }

    fn lib_text(&self) -> String {
        std::fs::read_to_string(self.ws.join("vendor/lib/lib.txt")).unwrap()
    }

    async fn why(&self) -> String {
        ready(&self.wt, &self.ws, "captain/t", "main")
            .await
            .unwrap_err()
    }
}

/// Real Claude, 12/23: main's tests broke, and the next card took the landed work out again.
#[tokio::test]
async fn a_landing_takes_its_submodule_along() {
    let s = setup();
    let sha = s.bump();
    let out = land(&s.wt, &s.ws, "captain/t", &sha, "main").await;
    assert!(
        matches!(&out, Landing::Merged(note, _) if !note.contains("submodule")),
        "{out:?}"
    );
    assert_eq!(s.lib_text(), "two\n");
    assert_eq!(sh_git(&s.ws, &["status", "--porcelain"]), "");
}

#[tokio::test]
async fn a_submodule_the_person_works_in_is_left_alone_and_named() {
    let s = setup();
    let sha = s.bump();
    std::fs::write(s.ws.join("vendor/lib/lib.txt"), "mine\n").unwrap();
    // As when it was changed while the landing was under way: it is not stopped for this one.
    let prev = sh_git(&s.ws, &["rev-parse", "HEAD"]);
    sh_git(&s.ws, &["merge", "-q", "--ff-only", "captain/t"]);
    let opts = s.wt.git_options(&s.ws);
    let said = follow(&s.ws, &prev, &sha, &opts).await.unwrap();
    assert!(
        said.contains("submodule update --init vendor/lib"),
        "{said}"
    );
    assert_eq!(s.lib_text(), "mine\n");
}

#[tokio::test]
async fn a_submodule_at_another_commit_is_not_called_the_persons_change() {
    let s = setup();
    s.bump();
    sh_git(&s.ws, &["merge", "-q", "--ff-only", "captain/t"]);
    let why = s.why().await;
    assert!(
        why.contains("submodule update vendor/lib`") && !why.contains("uncommitted"),
        "{why}"
    );
    std::fs::write(s.ws.join("README.md"), "mine\n").unwrap();
    assert!(s.why().await.contains("has uncommitted changes"));
}

/// Real Claude, 12/23: the card said to commit, and that put the markers into main.
#[tokio::test]
async fn unsolved_conflicts_are_named_with_what_left_them() {
    let s = setup();
    s.bump();
    let git = |args: &[&str]| sh_git(&s.ws, args);
    let fails = |args: &[&str]| {
        let mut cmd = std::process::Command::new("git");
        for (k, _) in std::env::vars_os() {
            if k.to_string_lossy().starts_with("GIT_") {
                cmd.env_remove(k);
            }
        }
        let who = ["-c", "user.name=a", "-c", "user.email=a@example.com"];
        let out = cmd.args(who).args(args).current_dir(&s.ws).output();
        assert!(!out.unwrap().status.success());
    };
    std::fs::write(s.ws.join("README.md"), "stashed\n").unwrap();
    git(&["stash", "-q"]);
    git(&["branch", "other"]);
    commit_file(&s.ws, "README.md", "main\n");
    fails(&["stash", "pop"]);
    let why = s.why().await;
    assert!(
        why.contains("not solved yet in: README.md.") && !why.contains("has uncommitted changes"),
        "{why}"
    );

    git(&["reset", "-q", "--hard"]);
    git(&["checkout", "-q", "other"]);
    commit_file(&s.ws, "README.md", "other\n");
    git(&["checkout", "-q", "main"]);
    fails(&["merge", "other"]);
    let why = s.why().await;
    assert!(
        why.contains("a merge with conflicts in: README.md."),
        "{why}"
    );
    assert!(why.contains(" merge --abort`"), "{why}");
    // Solved, and not committed yet.
    std::fs::write(s.ws.join("README.md"), "both\n").unwrap();
    git(&["add", "README.md"]);
    let why = s.why().await;
    assert!(why.contains("a merge that is not finished"), "{why}");

    git(&["merge", "--abort"]);
    fails(&["rebase", "other"]);
    let why = s.why().await;
    assert!(
        why.contains("a rebase with conflicts in: README.md."),
        "{why}"
    );
    assert!(!why.contains("detached HEAD"), "{why}");
}
