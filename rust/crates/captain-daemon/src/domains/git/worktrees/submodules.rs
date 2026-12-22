//! Commits that would go with a worktree: git keeps a submodule's repository inside the worktree's
//! own admin directory (`.git/worktrees/<task>/modules/`), not in the main one, so removing the
//! worktree deletes every commit made there that was not pushed. A clean `git status` says nothing
//! of it: main then pointed at a commit that existed nowhere (exploratory G4, 12/22).

use std::path::{Path, PathBuf};

use captain_core::WorktreeRecord;
use captain_protocol::CaptainError;

use super::super::cmd::{GitOptions, GitPin, git};
use super::Worktrees;

/// Deep enough for submodules of submodules under `vendor/…`; a bound, not a rule.
const MAX_DEPTH: usize = 12;

fn is_dir(p: &Path) -> bool {
    // Not through a link: it would lead out of the worktree, to something that stays.
    std::fs::symlink_metadata(p).is_ok_and(|m| m.is_dir())
}

/// Every submodule repository under a `modules` directory, nested ones too, with its name.
fn repositories(dir: &Path, name: &str, depth: usize, out: &mut Vec<(String, PathBuf)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.filter_map(Result::ok) {
        let path = e.path();
        if depth == 0 || !is_dir(&path) {
            continue;
        }
        let part = e.file_name().to_string_lossy().into_owned();
        let name = if name.is_empty() {
            part
        } else {
            format!("{name}/{part}")
        };
        if path.join("HEAD").is_file() && is_dir(&path.join("objects")) {
            repositories(&path.join("modules"), &name, depth - 1, out);
            out.push((name, path));
        } else {
            repositories(&path, &name, depth - 1, out);
        }
    }
}

/// `(path, commit)` of each submodule in `ls-files --stage -z` or `ls-tree -r -z` output.
fn links(out: &str) -> Vec<(String, String)> {
    out.split('\0')
        .filter(|l| l.starts_with("160000 "))
        .filter_map(|l| {
            let (meta, path) = l.split_once('\t')?;
            let sha = meta.split(' ').find(|w| super::state::is_sha(w))?;
            Some((path.to_owned(), sha.to_owned()))
        })
        .collect()
}

impl Worktrees {
    /// The submodules of a live worktree holding commits that are on no remote of theirs, sorted.
    pub(super) async fn unpushed_submodules(
        &self,
        w: &WorktreeRecord,
    ) -> Result<Vec<String>, CaptainError> {
        let dir = Path::new(&w.path);
        let mut repos = Vec::new();
        if let Some(GitPin::At { git_dir, .. }) = self.git_options(dir).pin {
            repositories(&git_dir.join("modules"), "", MAX_DEPTH, &mut repos);
        }
        // A repository an agent made in the worktree and committed as it is keeps its own `.git`.
        let staged = self.g(dir, &["ls-files", "--stage", "-z"]).await?;
        for (path, _) in links(&staged) {
            let own = dir.join(&path).join(".git");
            if is_dir(&own) {
                repos.push((path, own));
            }
        }
        if repos.is_empty() {
            return Ok(Vec::new());
        }
        // What the task started from is not its work, even when it was fetched by commit id and is
        // on no branch.
        let base = self
            .raw(dir, &["ls-tree", "-r", "-z", &w.base_sha])
            .await
            .stdout;
        let base: Vec<String> = links(&base).into_iter().map(|(_, sha)| sha).collect();
        let mut out = Vec::new();
        for (name, repo) in repos {
            if self.has_unpushed(&repo, &base).await {
                out.push(name);
            }
        }
        out.sort();
        out.dedup();
        Ok(out)
    }

    /// Fetched tags count as pushed: a submodule moved to a release is often on no branch.
    async fn has_unpushed(&self, repo: &Path, base: &[String]) -> bool {
        let opts = GitOptions {
            pin: Some(GitPin::At {
                git_dir: repo.to_path_buf(),
                work_tree: None,
                common_dir: repo.to_path_buf(),
            }),
            // Agents can write this repository's config, and a missing object would make git run
            // the transport it names.
            no_transport: true,
            ..self.git_options(repo)
        };
        let head = ["rev-parse", "--verify", "--quiet", "HEAD"];
        let born = Box::pin(git(repo, &head, &opts)).await.code == 0;
        let mut args = vec!["rev-list", "--max-count=1", "--ignore-missing"];
        args.extend(born.then_some("HEAD"));
        args.extend(["--branches", "--glob=refs/stash", "--not"]);
        args.extend(["--remotes", "--tags"]);
        args.extend(base.iter().map(String::as_str));
        let r = Box::pin(git(repo, &args, &opts)).await;
        // One git cannot read is not known to be safe to delete.
        r.code != 0 || !r.stdout.trim().is_empty()
    }
}

#[cfg(test)]
mod tests;
