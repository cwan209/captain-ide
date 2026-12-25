//! A new project often has no commit yet, and a task's branch must start from one: the first task
//! there failed with "make a first commit". Quoll makes an empty one itself. It writes the commit and
//! the branch only, so the person's files, staged or not, stay as they are.

use std::path::Path;

use captain_protocol::CaptainError;

use super::{Remote, Worktrees};
use crate::domains::git::cmd::{GitOptions, git};

/// How many of the person's files are named; the rest is a number.
const NAMED: usize = 20;

impl Worktrees {
    /// For a commit Quoll makes: the person's own identity when git has one; else the commit would
    /// fail outright.
    pub(in crate::domains) async fn identity(&self, repo: &Path) -> Vec<&'static str> {
        let email = self.raw(repo, &["config", "user.email"]).await;
        if email.code == 0 && !email.stdout.trim().is_empty() {
            return Vec::new();
        }
        vec![
            "-c",
            "user.name=Quoll",
            "-c",
            "user.email=captain@localhost",
        ]
    }

    async fn has_commits(&self, repo: &Path) -> bool {
        let any = self.raw(repo, &["rev-list", "-n", "1", "--all"]).await;
        // Git that cannot tell is no reason to write.
        any.code != 0 || !any.stdout.trim().is_empty()
    }

    /// Gives `repo` something to start from when it has no commit at all: what its remote has, else
    /// an empty commit on the branch the person is on.
    pub(super) async fn first_commit(&self, repo: &Path) -> Result<(), CaptainError> {
        if self.has_commits(repo).await {
            return Ok(());
        }
        let has_remote = !self.g(repo, &["remote"]).await?.trim().is_empty();
        if has_remote {
            // A second beginning beside the one over there could never be merged with it.
            if !matches!(self.remote(repo).await?, Remote::Is { .. }) {
                return Ok(());
            }
            let spec = format!("+refs/heads/*:{}", self.remote_ref(repo, "*").await);
            if self.fetch(repo, &spec, None).await.code != 0 || self.has_commits(repo).await {
                return Ok(());
            }
        }
        let branch = self.g(repo, &["symbolic-ref", "HEAD"]).await?;
        let empty = ["hash-object", "-t", "tree", "-w", "/dev/null"];
        let tree = self.g(repo, &empty).await?;
        let mut args = self.identity(repo).await;
        args.extend(["commit-tree", "-m", "Initial commit", tree.trim()]);
        let sha = self.g(repo, &args).await?;
        // Only where there is still none: two tasks may start at once.
        let zero = "0".repeat(sha.trim().len());
        let set = ["update-ref", branch.trim(), sha.trim(), &zero];
        let set = self.raw(repo, &set).await;
        if set.code != 0 {
            if self.has_commits(repo).await {
                return Ok(());
            }
            let why = set.stderr.trim();
            return Err(super::internal(format!(
                "could not make a first commit in {}: {why}",
                repo.display()
            )));
        }
        tracing::info!(repo = %repo.display(), "made an empty first commit");
        if has_remote {
            self.push_first(repo, branch.trim()).await;
        }
        Ok(())
    }

    /// To a remote that has nothing either. No pull request can be opened against a branch that is
    /// not there, and the first branch an agent pushes would become GitHub's default one.
    async fn push_first(&self, repo: &Path, branch: &str) {
        let opts = GitOptions {
            network: true,
            ..self.git_options(repo)
        };
        let remote = self.remote_name(repo).await;
        let spec = format!("{branch}:{branch}");
        let out = Box::pin(git(repo, &["push", "--quiet", &remote, &spec], &opts)).await;
        if out.code != 0 {
            tracing::warn!(why = out.stderr.trim(), "could not push the first commit");
        }
    }

    /// What an agent is told whose branch starts empty while the person has files that they never
    /// committed: it would take the project for a new one.
    pub(super) async fn never_committed(&self, repo: &Path, branch: &str) -> Option<String> {
        let here = ["ls-tree", "--name-only", &format!("refs/heads/{branch}")];
        let here = self.raw(repo, &here).await;
        if here.code != 0 || !here.stdout.trim().is_empty() {
            return None;
        }
        let files = [
            "-c",
            "core.quotePath=false",
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "--directory",
            "--no-empty-directory",
        ];
        let files = self.raw(repo, &files).await;
        let all: Vec<&str> = files.stdout.lines().collect();
        if files.code != 0 || all.is_empty() {
            return None;
        }
        let mut names = all
            .iter()
            .take(NAMED)
            .copied()
            .collect::<Vec<_>>()
            .join(", ");
        if all.len() > NAMED {
            names = format!("{names} and {} more", all.len() - NAMED);
        }
        Some(format!(
            "The person has not committed anything in this repository yet, so your directory starts empty. Their files are in {}: {names}. Read there what your task needs and change nothing in it. A file of theirs that your task changes: copy it into your directory first, and say so when you hand over.",
            repo.display()
        ))
    }
}

#[cfg(test)]
#[path = "first_commit_tests.rs"]
mod tests;
