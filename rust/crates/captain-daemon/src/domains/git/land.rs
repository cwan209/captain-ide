//! A finished tree in a repository with no PR host lands on the default branch itself (#347).
//! Pushing `captain/<root>` to an origin on this disk, or to no origin at all, left the default
//! branch where it was, so the next tree started from the old code and its workers blocked
//! (dogfood r3). Landing is a fast-forward only, in the person's main checkout, and only when that
//! checkout sits clean on the default branch: anything else is the person's to decide, and the
//! previous sha goes into the task's history so the move can be undone.

use std::fmt::Write as _;
use std::path::Path;

use super::cmd::{GitOptions, git};
use super::worktrees::Worktrees;

/// What landing did: a note for the task's history, or why it could not, for the person.
#[derive(Debug, PartialEq, Eq)]
pub enum Landing {
    /// The note, and the commit `base` now points at: the branch's own tip.
    Merged(String, String),
    Blocked(String),
}

/// Appended to a worker's prompt in a repository with no `origin` (Luke 12/20): its prompt says
/// to push, the push fails, and Captain relayed "push 失败" to the person as a worry.
pub const NO_ORIGIN_REPO: &str = "This repository has no remote (no `origin`): do not run `git push` and do not report a missing push. Commit on your branch; Captain merges it locally and lands the finished work on the repository's main branch.";

/// How a worker pushes, appended only where the repository has an `origin`: in a repository
/// without one it contradicted [`NO_ORIGIN_REPO`] (Mac mini check 12/20).
pub const ORIGIN_PUSH_WORKER: &str = "Push with `git push origin captain/<your task id>`. A push with a `:` refspec (`HEAD:captain/…`) is refused by a fixed rule, not by anyone’s decision: run that plain form instead, which needs nobody’s approval, also when the brief or a message says otherwise.";

/// The leader's side of [`ORIGIN_PUSH_WORKER`].
pub const ORIGIN_PUSH_LEADER: &str = "Pushing is never the person’s job: each worker pushes its own branch with `git push origin captain/<its task id>` (a refspec with `:` is refused, so a worker whose push is refused should use that form), Captain merges finished subtasks into this task’s branch, and when the tree passes Captain pushes it and opens its PR (or one per subtask as each passes, where the plan says so). Never ask the person or a worker to push, merge or open a PR beyond that; before you report a push missing, check it (`git ls-remote origin` or the task log). A worker whose push was refused hit a fixed rule against `:` refspecs (`HEAD:captain/…`), not a permission decision: answer it yourself with the plain form and tell it to run that; never ask the person about a push.";

/// True when the repository has no `origin` to push to at all.
pub async fn has_no_origin(worktrees: &Worktrees, repo: &Path) -> bool {
    let opts = worktrees.git_options(repo);
    let r = Box::pin(git(repo, &["remote", "get-url", "--push", "origin"], &opts)).await;
    r.code != 0 || r.stdout.trim().is_empty()
}

/// Fast-forwards `base` in `repo`'s own checkout to `branch`, never forcing anything.
pub async fn land(worktrees: &Worktrees, repo: &Path, branch: &str, base: &str) -> Landing {
    let opts = worktrees.git_options(repo);
    let run = |args: Vec<String>| {
        let opts = opts.clone();
        async move {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            Box::pin(git(repo, &args, &opts)).await
        }
    };
    let manual = format!(
        "Merge it yourself when ready: git -C {} merge --ff-only {branch}",
        repo.display()
    );
    let head = run(vec![
        "symbolic-ref".into(),
        "--quiet".into(),
        "--short".into(),
        "HEAD".into(),
    ])
    .await;
    let on = head.stdout.trim();
    if head.code != 0 || on != base {
        let on = if on.is_empty() { "a detached HEAD" } else { on };
        return Landing::Blocked(format!(
            "There is no PR host, so Captain merges a finished tree into {base} itself, but {} is \
             on {on}, not {base}. {branch} is left unmerged and the next tree would start without \
             it. {manual}",
            repo.display()
        ));
    }
    let status = run(vec![
        "status".into(),
        "--porcelain".into(),
        "--untracked-files=no".into(),
    ])
    .await;
    if status.code != 0 || !status.stdout.trim().is_empty() {
        return Landing::Blocked(format!(
            "There is no PR host, so Captain merges a finished tree into {base} itself, but {} \
             has uncommitted changes. {branch} is left unmerged and the next tree would start \
             without it. Commit or stash them, then: git -C {} merge --ff-only {branch}",
            repo.display(),
            repo.display()
        ));
    }
    let prev = run(vec!["rev-parse".into(), "HEAD".into()]).await;
    let prev = prev.stdout.trim().to_owned();
    let merged = run(vec![
        "merge".into(),
        "--ff-only".into(),
        "--quiet".into(),
        branch.to_owned(),
    ])
    .await;
    if merged.code != 0 {
        return Landing::Blocked(format!(
            "There is no PR host, so Captain tried to fast-forward {base} to {branch}, but git \
             refused ({}). {base} has probably moved on since the tree started: merge or rebase \
             {branch} yourself; Captain does not force it.",
            merged.stderr.trim()
        ));
    }
    let now = run(vec!["rev-parse".into(), "HEAD".into()]).await;
    let mut note = format!(
        "No PR host: merged {branch} into {base} by fast-forward, {} → {}. Previous {base} was \
         {prev}; to undo: git -C {} reset --keep {prev}",
        short(&prev),
        short(now.stdout.trim()),
        repo.display()
    );
    if worktrees.local_origin_dir(repo).await.is_some() {
        let push = Box::pin(git(
            repo,
            &["push", "origin", &format!("{base}:{base}")],
            &GitOptions {
                network: true,
                ..opts.clone()
            },
        ))
        .await;
        if push.code == 0 {
            let _ = write!(note, ". Pushed {base} to origin.");
        } else {
            let _ = write!(
                note,
                ". Could not push {base} to origin ({}); origin is left as it was.",
                push.stderr.trim()
            );
        }
    }
    Landing::Merged(note, now.stdout.trim().to_owned())
}

fn short(sha: &str) -> &str {
    sha.get(..7).unwrap_or(sha)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::domains::git::worktrees::WorktreeDeps;
    use crate::testkit::{commit_file, init_repo, runtime_at, sh_git, store};

    fn setup(dir: &Path) -> (Arc<Worktrees>, std::path::PathBuf) {
        let ws = dir.join("ws");
        init_repo(&ws);
        let rt = runtime_at(&dir.join("home"));
        let wt = Worktrees::new(WorktreeDeps {
            store: store(&rt),
            workspace: ws.clone(),
            worktrees_dir: dir.join("home/worktrees"),
            git_env: None,
            on_removed: None,
            integration: None,
        });
        sh_git(&ws, &["branch", "captain/t"]);
        sh_git(&ws, &["checkout", "-q", "captain/t"]);
        commit_file(&ws, "new.txt", "x\n");
        (wt, ws)
    }

    fn head_of(ws: &Path, name: &str) -> String {
        sh_git(ws, &["rev-parse", name])
    }

    #[tokio::test]
    async fn fast_forwards_a_clean_default_checkout_and_records_the_old_sha() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, ws) = setup(dir.path());
        sh_git(&ws, &["checkout", "-q", "main"]);
        let before = head_of(&ws, "main");
        assert!(has_no_origin(&wt, &ws).await);
        let out = land(&wt, &ws, "captain/t", "main").await;
        let Landing::Merged(note, _) = out else {
            panic!("{out:?}")
        };
        assert_eq!(head_of(&ws, "main"), head_of(&ws, "captain/t"));
        assert!(note.contains(&before), "{note}");
        assert!(ws.join("new.txt").exists());
    }

    #[tokio::test]
    async fn another_branch_checked_out_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, ws) = setup(dir.path());
        let before = head_of(&ws, "main");
        let out = land(&wt, &ws, "captain/t", "main").await;
        assert!(
            matches!(&out, Landing::Blocked(w) if w.contains("is on captain/t")),
            "{out:?}"
        );
        assert_eq!(head_of(&ws, "main"), before);
    }

    #[tokio::test]
    async fn uncommitted_changes_block_the_merge() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, ws) = setup(dir.path());
        sh_git(&ws, &["checkout", "-q", "main"]);
        let before = head_of(&ws, "main");
        std::fs::write(ws.join("README.md"), "edited\n").unwrap();
        let out = land(&wt, &ws, "captain/t", "main").await;
        assert!(
            matches!(&out, Landing::Blocked(w) if w.contains("uncommitted")),
            "{out:?}"
        );
        assert_eq!(head_of(&ws, "main"), before);
    }

    #[tokio::test]
    async fn a_diverged_default_branch_is_never_forced() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, ws) = setup(dir.path());
        sh_git(&ws, &["checkout", "-q", "main"]);
        commit_file(&ws, "other.txt", "y\n");
        let before = head_of(&ws, "main");
        let out = land(&wt, &ws, "captain/t", "main").await;
        assert!(
            matches!(&out, Landing::Blocked(w) if w.contains("does not force")),
            "{out:?}"
        );
        assert_eq!(head_of(&ws, "main"), before);
    }

    #[tokio::test]
    async fn a_local_origin_gets_the_new_default_branch() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, ws) = setup(dir.path());
        sh_git(&ws, &["checkout", "-q", "main"]);
        let origin = dir.path().join("origin.git");
        sh_git(
            dir.path(),
            &["init", "-q", "--bare", origin.to_str().unwrap()],
        );
        sh_git(&ws, &["remote", "add", "origin", origin.to_str().unwrap()]);
        assert!(!has_no_origin(&wt, &ws).await);
        let out = land(&wt, &ws, "captain/t", "main").await;
        assert!(
            matches!(&out, Landing::Merged(n, _) if n.contains("Pushed main")),
            "{out:?}"
        );
        assert_eq!(head_of(&origin, "main"), head_of(&ws, "captain/t"));
    }
}
