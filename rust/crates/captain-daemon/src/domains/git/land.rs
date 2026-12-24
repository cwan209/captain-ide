//! A finished tree in a repository with no PR host lands on the default branch itself (#347).
//! Pushing `captain/<root>` to an origin on this disk, or to no origin at all, left the default
//! branch where it was, so the next tree started from the old code and its workers blocked
//! (dogfood r3). Landing is a fast-forward only, in the person's main checkout, and only when that
//! checkout sits clean on the default branch: anything else is the person's to decide, and the
//! previous sha goes into the task's history so the move can be undone. Other work that landed
//! first is merged into the branch before this (`ship/landing.rs`).

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use captain_protocol::CaptainError;

use super::checkout_state::{follow, half_way, only_submodules};
use super::cmd::{GitOptions, GitPin, git};
use super::fast_forward::Left;
use super::worktrees::{Remote, Worktrees, untracked_added};

/// What landing did.
#[derive(Debug, PartialEq, Eq)]
pub enum Landing {
    /// A note for the task's history, and the commit `base` now points at: the landed one.
    Merged(String, String),
    /// `base` has commits the branch lacks.
    Moved,
    /// Why only the person can go on, for a card.
    Blocked(String),
}

/// Appended to a worker's prompt in a repository with no `origin` (Luke 12/20): its prompt says
/// to push, the push fails, and Captain relayed "push 失败" to the person as a worry.
pub const NO_ORIGIN_REPO: &str = "This repository has no remote (no `origin`): do not run `git push` and do not report a missing push. Commit on your branch; Captain merges it locally and lands the finished work on the repository's main branch.";

/// The same with several remotes and nothing that says which one is meant.
pub const UNCLEAR_REMOTE_REPO: &str = "This repository has several remotes and none is called `origin`, so Captain does not know where work goes: do not run `git push` and do not report a missing push. Commit on your branch; Captain asks the person when the work is finished.";

/// What an agent is told about pushing from `repo`.
pub async fn how_to_push(worktrees: &Worktrees, repo: &Path, branch: &str, leads: bool) -> String {
    let name = match worktrees.remote(repo).await {
        Ok(Remote::Missing) => return NO_ORIGIN_REPO.to_owned(),
        Ok(Remote::Unclear(_)) => return UNCLEAR_REMOTE_REPO.to_owned(),
        Ok(Remote::Is { name, .. }) => name,
        Err(_) => "origin".to_owned(),
    };
    let text = if leads {
        ORIGIN_PUSH_LEADER
    } else {
        ORIGIN_PUSH_WORKER
    };
    text.replace("<branch>", branch)
        .replace("push origin ", &format!("push {name} "))
        .replace("ls-remote origin", &format!("ls-remote {name}"))
}

/// How a worker pushes, appended only where the repository has an `origin`: in a repository
/// without one it contradicted [`NO_ORIGIN_REPO`] (Mac mini check 12/20).
pub const ORIGIN_PUSH_WORKER: &str = "Push with `git push origin <branch>`. A push with a `:` refspec (`HEAD:<branch>`) is refused by a fixed rule, not by anyone’s decision: run that plain form instead, which needs nobody’s approval, also when the brief or a message says otherwise.";

/// The leader's side of [`ORIGIN_PUSH_WORKER`].
pub const ORIGIN_PUSH_LEADER: &str = "Pushing is never the person’s job: each worker pushes its own branch with `git push origin <its branch>` (a refspec with `:` is refused, so a worker whose push is refused should use that form), Captain merges finished subtasks into this task’s branch, and when the tree passes Captain pushes it and opens its PR (or one per subtask as each passes, where the plan says so). Never ask the person or a worker to push, merge or open a PR beyond that; before you report a push missing, check it (`git ls-remote origin` or the task log). A worker whose push was refused hit a fixed rule against `:` refspecs (`HEAD:<branch>`), not a permission decision: answer it yourself with the plain form and tell it to run that; never ask the person about a push.";

/// True when there is no remote to push to, or nothing says which of several.
pub async fn has_no_origin(worktrees: &Worktrees, repo: &Path) -> Result<bool, CaptainError> {
    Ok(!matches!(worktrees.remote(repo).await?, Remote::Is { .. }))
}

/// Landing would surprise a person who expects a PR, and a push could go to somebody else's.
pub(super) fn which_remote(repo: &Path, branch: &str, base: &str, names: &[String]) -> String {
    format!(
        "This repository has several remotes ({}) and none is called origin, so Captain does not know where to push the work and open its pull request. {} Say which one: {} config remote.pushDefault <name>, then try again. Or merge it into {base} without a pull request: {}",
        names.join(", "),
        kept(branch, base),
        git_in(repo),
        by_hand(repo, branch)
    )
}

/// Opens every card about a landing: `ship/cards.rs` and the desktop app know them by it.
pub(super) const NO_HOST: &str = "There is no PR host, so Captain ";

pub(super) fn no_host(base: &str) -> String {
    format!("{NO_HOST}merges finished work into {base} itself, but")
}

/// How the person merges `branch` by hand; the last thing on a card, on its own.
pub(super) fn by_hand(repo: &Path, branch: &str) -> String {
    format!("{} merge --no-edit {branch}", git_in(repo))
}

fn quoted(path: &Path) -> String {
    let path = path.display().to_string();
    let plain = |c: char| c.is_alphanumeric() || "/._-+@".contains(c);
    if path.chars().all(plain) {
        path
    } else {
        format!("'{}'", path.replace('\'', "'\\''"))
    }
}

pub(super) fn git_in(repo: &Path) -> String {
    format!("git -C {}", quoted(repo))
}

/// Where the work is while it has not landed.
pub(super) fn kept(branch: &str, base: &str) -> String {
    format!(
        "Nothing is lost: the work is on the branch {branch}. New tasks start without it until it is in {base}."
    )
}

/// On a card about an unfinished landing: `ship/cards.rs` tries it again once the checkout is right.
pub(super) const RETRIED: &str = "Captain then tries again by itself.";

/// What the person is told while `repo` is not as it was before an unfinished landing.
fn half_done(repo: &Path, branch: &str, base: &str, left: &Left) -> String {
    let (start, kept, at) = (no_host(base), kept(branch, base), repo.display());
    match left {
        Left::Lock(lock) => format!(
            "{start} an earlier merge into {at} was cut off, so some files there may be the new version already: do not commit there yet. Git's lock is still there, and Captain does not remove it, as it could be yours. {kept} If no git command of yours is running there, run: rm {}\n{RETRIED}",
            quoted(lock)
        ),
        Left::NotYet(why) => format!(
            "{start} an earlier merge into {at} was cut off, so some files there may be the new version already: do not commit there yet. Captain could not put them back so far: {why}. {kept} Once that is settled, {RETRIED}"
        ),
        Left::Changed(files) => format!(
            "{start} a merge into {at} did not finish. Captain put back what git had written, but not these files, which are neither the old nor the new version: {}. {kept} Look at them with `{} diff`, and once they are as you want them, commit or stash them and run: {}",
            files.join(", "),
            git_in(repo),
            by_hand(repo, branch)
        ),
    }
}

/// The checkout of `repo` that has `base`: `repo` itself, or another worktree of the person's (a
/// second one next to a clone, a bare repository with a directory per branch). Landing asked the
/// person to switch `repo` to `base` there, which git refuses while another worktree is on it.
/// `repo` when there is none.
pub(super) async fn checkout_on(worktrees: &Worktrees, repo: &Path, base: &str) -> PathBuf {
    let opts = worktrees.git_options(repo);
    let list = Box::pin(git(repo, &["worktree", "list", "--porcelain"], &opts)).await;
    let on = format!("branch refs/heads/{base}");
    let mut found = Vec::new();
    for entry in list.stdout.split("\n\n") {
        let path = entry
            .lines()
            .next()
            .and_then(|l| l.strip_prefix("worktree "));
        if let Some(path) = path.map(Path::new)
            && entry.lines().any(|l| l == on)
            && path.is_dir()
        {
            found.push(path.to_owned());
        }
    }
    if found.iter().any(|p| real(p) == real(repo)) {
        return repo.to_owned();
    }
    let tasks = real(Path::new(&worktrees.path_for("")));
    let common = worktrees.common_dir(repo).await;
    for path in found {
        // Agents can write git's list: only a directory whose own `.git` says the same, and never
        // a task's.
        if !real(&path).starts_with(&tasks)
            && common.is_some()
            && worktrees.common_dir(&path).await == common
        {
            return path;
        }
    }
    repo.to_owned()
}

fn real(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned())
}

/// Whether `repo`'s own checkout can take a landing: clean, and on `base`. Else what the person
/// can do about it.
pub(super) async fn ready(
    worktrees: &Worktrees,
    repo: &Path,
    branch: &str,
    base: &str,
) -> Result<(), String> {
    if let Err(left) = worktrees.put_right(repo).await {
        return Err(half_done(repo, branch, base, &left));
    }
    let opts = worktrees.git_options(repo);
    // Ignored files (`.env`) too: by default git replaces those without a word, and their content is
    // in no commit (exploratory G1, 12/22). `--no-overwrite-ignore` stops only a fast-forward, not
    // the merge the person may have to make by hand, so the card names them.
    let range = format!("refs/heads/{base}...refs/heads/{branch}");
    let mine = untracked_added(repo, &range, &opts).await;
    let (start, mut kept) = (no_host(base), kept(branch, base));
    let merge = by_hand(repo, branch);
    if !mine.is_empty() {
        let _ = write!(kept, " {}", also_adds(repo, &mine));
    }
    let no_files = Box::pin(git(repo, &["config", "--bool", "core.bare"], &opts)).await;
    if no_files.stdout.trim() == "true" && !linked(&opts) {
        return Err(format!(
            "{start} {} is a bare repository and none of its worktrees is on {base}. {kept} To move {base} to it: {} fetch . {branch}:{base}",
            repo.display(),
            git_in(repo)
        ));
    }
    // Before the branch: a rebase leaves the checkout on none, and git refuses to switch then.
    if let Some(state) = half_way(repo, &opts).await {
        return Err(format!("{start} {state}. {kept} Then run: {merge}"));
    }
    // Not `--short`: with a tag of the same name git prints `heads/main` (exploratory G37).
    let head = ["symbolic-ref", "--quiet", "HEAD"];
    let head = Box::pin(git(repo, &head, &opts)).await;
    let on = head.stdout.trim();
    let on = on.strip_prefix("refs/heads/").unwrap_or(on);
    if head.code != 0 || on != base {
        let on = if on.is_empty() { "a detached HEAD" } else { on };
        return Err(format!(
            "{start} {} is on {on}, not {base}, and Captain does not switch branches under you. {kept} To merge it: {} switch {base} && {merge}",
            repo.display(),
            git_in(repo)
        ));
    }
    let status = ["status", "--porcelain", "--untracked-files=no"];
    let status = Box::pin(git(repo, &status, &opts)).await;
    if status.code != 0 {
        return Err(format!(
            "{start} git could not tell whether {} is clean: {}. {kept} To merge it: {merge}",
            repo.display(),
            status.stderr.trim().trim_end_matches('.')
        ));
    }
    let links = only_submodules(repo, &opts).await;
    if !links.is_empty() {
        return Err(format!(
            "{start} these submodules in {} are at another commit than {base} asks for: {}. If that is not on purpose, bring them back with `{} submodule update {}`; if it is, commit it. {kept} Then run: {merge}",
            repo.display(),
            links.join(", "),
            git_in(repo),
            links.join(" ")
        ));
    }
    if !status.stdout.trim().is_empty() {
        return Err(format!(
            "{start} {} has uncommitted changes, which Captain never touches. {kept} Commit or stash your changes, then run: {merge}",
            repo.display()
        ));
    }
    if !mine.is_empty() {
        return Err(format!("{start} {kept} Then run: {merge}"));
    }
    Ok(())
}

/// A worktree beside its repository. One of a bare repository reads `core.bare` too.
fn linked(at: &GitOptions) -> bool {
    matches!(&at.pin, Some(GitPin::At { git_dir, common_dir, .. }) if git_dir != common_dir)
}

fn also_adds(repo: &Path, files: &[String]) -> String {
    format!(
        "{} has files that are not in git and that this work also adds: {}. Move them away first, or merging replaces them for good.",
        repo.display(),
        files.join(", ")
    )
}

/// The files git names (one per line, after a tab) when it will not write over them.
fn in_the_way(stderr: &str) -> Vec<String> {
    stderr
        .lines()
        .filter_map(|l| l.strip_prefix('\t'))
        .map(str::to_owned)
        .collect()
}

/// Fast-forwards `base` in `repo`'s own checkout to `sha`, the tip of `branch` that was checked,
/// never forcing anything.
pub async fn land(
    worktrees: &Worktrees,
    repo: &Path,
    branch: &str,
    sha: &str,
    base: &str,
) -> Landing {
    if let Err(why) = ready(worktrees, repo, branch, base).await {
        return Landing::Blocked(why);
    }
    let opts = worktrees.git_options(repo);
    let run = |args: Vec<String>| {
        let opts = opts.clone();
        async move {
            let args: Vec<&str> = args.iter().map(String::as_str).collect();
            Box::pin(git(repo, &args, &opts)).await
        }
    };
    let prev = run(vec!["rev-parse".into(), "HEAD".into()]).await;
    let prev = prev.stdout.trim().to_owned();
    let merged = match worktrees.fast_forward(repo, base, &prev, sha).await {
        Ok(out) => out,
        Err(left) => return Landing::Blocked(half_done(repo, branch, base, &left)),
    };
    if merged.code != 0 {
        // The person went on working since it was checked: the same card as if they had before.
        if let Err(why) = ready(worktrees, repo, branch, base).await {
            return Landing::Blocked(why);
        }
        let inside = vec![
            "merge-base".into(),
            "--is-ancestor".into(),
            "HEAD".into(),
            sha.to_owned(),
        ];
        // 1 = not an ancestor: `base` moved on. Else git refused for another reason.
        if run(inside).await.code == 1 {
            return Landing::Moved;
        }
        let files = in_the_way(&merged.stderr);
        let why = if merged.timed_out {
            format!(
                "git took too long to update {} and was stopped. The files there are as they were before.",
                repo.display()
            )
        } else if files.is_empty() {
            format!(
                "git refused: {}.",
                merged.stderr.trim().trim_end_matches('.')
            )
        } else {
            also_adds(repo, &files)
        };
        return Landing::Blocked(format!(
            "{} {why} {} Then run: {}",
            no_host(base),
            kept(branch, base),
            by_hand(repo, branch)
        ));
    }
    let now = run(vec!["rev-parse".into(), "HEAD".into()]).await;
    let now = now.stdout.trim().to_owned();
    let note = published(worktrees, repo, branch, base, &prev, &now).await;
    Landing::Merged(note, now)
}

/// Once `base` moved from `prev` to `now`: brings an origin on this disk along, and says what was
/// done.
pub(super) async fn published(
    worktrees: &Worktrees,
    repo: &Path,
    branch: &str,
    base: &str,
    prev: &str,
    now: &str,
) -> String {
    let mut note = format!(
        "No PR host: merged {branch} into {base} by fast-forward, {} → {}. Previous {base} was \
         {prev}; to undo: git -C {} reset --keep {prev}",
        short(prev),
        short(now),
        repo.display()
    );
    if worktrees.local_origin_dir(repo).await.is_some() {
        let remote = worktrees.remote_name(repo).await;
        let push = Box::pin(git(
            repo,
            &[
                "push",
                &remote,
                &format!("refs/heads/{base}:refs/heads/{base}"),
            ],
            &GitOptions {
                network: true,
                ..worktrees.git_options(repo)
            },
        ))
        .await;
        if push.code == 0 {
            let _ = write!(note, ". Pushed {base} to {remote}");
        } else {
            let _ = write!(
                note,
                ". Could not push {base} to {remote} ({}); {remote} is left as it was",
                push.stderr.trim()
            );
        }
    }
    if let Some(left) = follow(repo, prev, now, &worktrees.git_options(repo)).await {
        let _ = write!(note, ". {left}");
    }
    note
}

/// Starts the history entry of a landing: `published`, as a task's log shows it.
pub(super) const LANDED_NOTE: &str = "note: No PR host: merged ";

/// Starts the history entry of a finished task whose branch adds nothing to the default one.
pub(super) const NOTHING_NOTE: &str = "Nothing to open a PR for: ";

/// Whether a history entry says that a finished task needs no PR: landed without one, or empty.
pub(crate) fn needs_no_pr(note: &str) -> bool {
    note.starts_with(LANDED_NOTE)
        || (note.strip_prefix("note: ")).is_some_and(|n| n.starts_with(NOTHING_NOTE))
}

/// The default branch before and after the landing a history entry tells of; the second shortened.
pub(super) fn landing_of(note: &str) -> Option<(&str, &str)> {
    let (_, after) = note.strip_prefix(LANDED_NOTE)?.split_once(" → ")?;
    let (_, before) = after.split_once(" was ")?;
    Some((before.split(';').next()?, after.get(..7)?))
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

    async fn land_tip(wt: &Worktrees, ws: &Path) -> Landing {
        let sha = head_of(ws, "captain/t");
        land(wt, ws, "captain/t", &sha, "main").await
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
        assert!(has_no_origin(&wt, &ws).await.unwrap());
        let out = land_tip(&wt, &ws).await;
        let Landing::Merged(note, _) = out else {
            panic!("{out:?}")
        };
        assert_eq!(head_of(&ws, "main"), head_of(&ws, "captain/t"));
        assert!(note.contains(&before), "{note}");
        assert!(ws.join("new.txt").exists());
    }

    /// Exploratory G37 (12/22): a short name means the tag to git, not the branch.
    #[tokio::test]
    async fn tags_named_like_the_branches_change_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, ws) = setup(dir.path());
        sh_git(&ws, &["checkout", "-q", "main"]);
        let origin = dir.path().join("origin.git");
        let at = origin.to_str().unwrap();
        sh_git(dir.path(), &["init", "-q", "--bare", at]);
        sh_git(&ws, &["remote", "add", "origin", at]);
        sh_git(&ws, &["tag", "main"]);
        sh_git(&ws, &["tag", "captain/t", "main"]);
        let sha = head_of(&ws, "refs/heads/captain/t");
        let out = land(&wt, &ws, "captain/t", &sha, "main").await;
        assert!(
            matches!(&out, Landing::Merged(n, _) if n.contains("Pushed main")),
            "{out:?}"
        );
        assert_eq!(head_of(&ws, "refs/heads/main"), sha);
        assert_eq!(head_of(&origin, "refs/heads/main"), sha);
    }

    #[tokio::test]
    async fn another_branch_checked_out_is_left_alone() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, ws) = setup(dir.path());
        let before = head_of(&ws, "main");
        let out = land_tip(&wt, &ws).await;
        assert!(
            matches!(&out, Landing::Blocked(w) if w.contains("is on captain/t")),
            "{out:?}"
        );
        assert_eq!(head_of(&ws, "main"), before);
    }

    /// Exploratory MR38 (12/23): the task ran in the person's second worktree. The card said to
    /// switch that one to main, which git refuses: the clone beside it is on main.
    #[tokio::test]
    async fn the_worktree_that_is_on_the_default_branch_takes_it() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, ws) = setup(dir.path());
        assert_eq!(checkout_on(&wt, &ws, "main").await, ws, "nobody is on it");
        let agents = wt.path_for("t");
        sh_git(&ws, &["worktree", "add", "-q", &agents, "main"]);
        assert_eq!(checkout_on(&wt, &ws, "main").await, ws, "a task's own");
        sh_git(&ws, &["worktree", "remove", &agents]);
        let other = dir.path().join("other");
        sh_git(
            &ws,
            &["worktree", "add", "-q", other.to_str().unwrap(), "main"],
        );
        let at = checkout_on(&wt, &ws, "main").await;
        assert_eq!(real(&at), real(&other));
        assert_eq!(checkout_on(&wt, &ws, "captain/t").await, ws);
        let sha = head_of(&ws, "captain/t");
        let out = land(&wt, &at, "captain/t", &sha, "main").await;
        assert!(matches!(&out, Landing::Merged(..)), "{out:?}");
        assert!(other.join("new.txt").exists());
    }

    /// Exploratory MR39 (12/23): "has uncommitted changes" about a bare repository.
    #[tokio::test]
    async fn a_bare_repository_gives_a_command_that_works() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, ws) = setup(dir.path());
        let bare = dir.path().join("proj");
        std::fs::create_dir(&bare).unwrap();
        let (from, to) = (ws.to_str().unwrap(), bare.join(".bare"));
        let clone = ["clone", "-q", "--bare", from, to.to_str().unwrap()];
        sh_git(dir.path(), &clone);
        std::fs::write(bare.join(".git"), "gitdir: ./.bare\n").unwrap();
        assert_eq!(checkout_on(&wt, &bare, "main").await, bare);
        let out = land_tip(&wt, &bare).await;
        let Landing::Blocked(why) = out else {
            panic!("{out:?}")
        };
        assert!(!why.contains("uncommitted"), "{why}");
        let (_, cmd) = why.split_once("To move main to it: git -C ").unwrap();
        let args: Vec<&str> = cmd.split(' ').skip(1).collect();
        sh_git(&bare, &args);
        assert_eq!(head_of(&bare, "main"), head_of(&bare, "captain/t"));
    }

    #[tokio::test]
    async fn uncommitted_changes_block_the_merge() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, ws) = setup(dir.path());
        sh_git(&ws, &["checkout", "-q", "main"]);
        let before = head_of(&ws, "main");
        std::fs::write(ws.join("README.md"), "edited\n").unwrap();
        let out = land_tip(&wt, &ws).await;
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
        let out = land_tip(&wt, &ws).await;
        assert_eq!(out, Landing::Moved);
        assert_eq!(head_of(&ws, "main"), before);
    }

    #[tokio::test]
    async fn a_file_outside_git_that_would_be_overwritten_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, ws) = setup(dir.path());
        sh_git(&ws, &["checkout", "-q", "main"]);
        std::fs::write(ws.join("new.txt"), "mine\n").unwrap();
        let out = land_tip(&wt, &ws).await;
        assert!(
            matches!(&out, Landing::Blocked(w) if w.contains("also adds: new.txt. Move them")
                && w.ends_with("merge --no-edit captain/t")),
            "{out:?}"
        );
        assert_eq!(
            std::fs::read_to_string(ws.join("new.txt")).unwrap(),
            "mine\n"
        );
    }

    /// Exploratory G1 (12/22): the person's own `.env` was replaced and gone for good.
    #[tokio::test]
    async fn an_ignored_file_of_the_persons_is_never_replaced() {
        let dir = tempfile::tempdir().unwrap();
        let (wt, ws) = setup(dir.path());
        std::fs::create_dir(ws.join("cfg")).unwrap();
        std::fs::write(ws.join("cfg/.env"), "from the task\n").unwrap();
        sh_git(&ws, &["add", "-f", "cfg/.env"]);
        sh_git(&ws, &["commit", "-qm", "env"]);
        sh_git(&ws, &["checkout", "-q", "main"]);
        commit_file(&ws, ".gitignore", ".env\n");
        std::fs::create_dir_all(ws.join("cfg")).unwrap();
        std::fs::write(ws.join("cfg/.env"), "mine\n").unwrap();
        let mine = || std::fs::read_to_string(ws.join("cfg/.env")).unwrap();

        // The branch lacks main's last commit: a merge by hand would replace the file.
        let why = ready(&wt, &ws, "captain/t", "main").await.unwrap_err();
        assert!(why.contains("also adds: cfg/.env. Move them"), "{why}");
        std::fs::write(ws.join("README.md"), "edited\n").unwrap();
        let why = ready(&wt, &ws, "captain/t", "main").await.unwrap_err();
        assert!(
            why.contains("uncommitted") && why.contains("cfg/.env"),
            "{why}"
        );
        sh_git(&ws, &["checkout", "-q", "README.md"]);

        sh_git(&ws, &["branch", "tmp", "captain/t"]);
        sh_git(&ws, &["worktree", "add", "-q", "../w", "tmp"]);
        let w = dir.path().join("w");
        sh_git(&w, &["merge", "-q", "--no-edit", "main"]);
        let sha = head_of(&ws, "tmp");
        let out = land(&wt, &ws, "tmp", &sha, "main").await;
        assert!(matches!(out, Landing::Blocked(_)), "{out:?}");
        assert_eq!(mine(), "mine\n");
        // Git itself refuses too, for a file made after the check.
        let opts = wt.git_options(&ws);
        let ff = ["merge", "--ff-only", "--no-overwrite-ignore", "tmp"];
        assert_ne!(git(&ws, &ff, &opts).await.code, 0);
        assert_eq!(mine(), "mine\n");
    }

    #[test]
    fn a_path_with_spaces_is_quoted_in_the_command() {
        assert_eq!(
            by_hand(Path::new("/r/my app"), "b"),
            "git -C '/r/my app' merge --no-edit b"
        );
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
        assert!(!has_no_origin(&wt, &ws).await.unwrap());
        let out = land_tip(&wt, &ws).await;
        assert!(
            matches!(&out, Landing::Merged(n, _) if n.contains("Pushed main")),
            "{out:?}"
        );
        assert_eq!(head_of(&origin, "main"), head_of(&ws, "captain/t"));
    }
}
