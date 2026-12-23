//! Undoing what changed in a worktree while it was being verified (#175: `xxd a b` overwrote b).
//!
//! Nobody can tell whether the verifier did it or the person, who may have the directory open in an
//! editor: their edits were reverted and their new files deleted without a word (exploratory G2,
//! 12/22). So what is undone is first kept on a branch of its own, and the caller names it.

use std::collections::HashSet;
use std::path::Path;

use captain_protocol::CaptainError;

use super::saved::Snapshot;
use super::state::is_build_junk;
use super::{TaskPlace, Worktrees, branch_of};

/// What was changed during a check, as kept before it was undone.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Kept {
    pub branch: String,
    pub files: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Undo {
    /// The worktree is back to how it was. When not, what changed is still there, or in `kept`.
    pub done: bool,
    /// `None` when nothing was undone, or only caches a test run makes again.
    pub kept: Option<Kept>,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct Changes {
    tracked: Vec<String>,
    untracked: Vec<String>,
}

impl Worktrees {
    /// Puts a worktree back to `before` from [`Worktrees::state_of`], keeping what it undoes. Only
    /// paths that were clean before are touched, so a worker's uncommitted work is never thrown
    /// away; a moved HEAD, a path that was already dirty, or a change that cannot be kept is left
    /// for the person.
    pub async fn undo(
        &self,
        place: &TaskPlace,
        task_id: &str,
        before: &str,
    ) -> Result<Undo, CaptainError> {
        let TaskPlace::Git { path, .. } = place else {
            return Ok(Undo::default());
        };
        let dir = Path::new(path);
        let now = self.state(dir).await?;
        if now == before {
            return Ok(Undo {
                done: true,
                kept: None,
            });
        }
        let Some(changes) = changes_since(before, &now) else {
            return Ok(Undo::default());
        };
        let new = changes.untracked.iter().filter(|p| !is_build_junk(p));
        let files: Vec<String> = changes.tracked.iter().chain(new).cloned().collect();
        let kept = if files.is_empty() {
            None
        } else {
            let msg = "Changed while the task was being verified";
            let Snapshot::Commit(sha) = self.snapshot(dir, msg).await? else {
                return Ok(Undo::default());
            };
            // Somebody is still writing there: the copy may miss what they wrote last.
            if self.state(dir).await? != now {
                return Ok(Undo::default());
            }
            let branch = self.keep_on_branch(task_id, dir, &sha).await?;
            Some(Kept { branch, files })
        };
        let done =
            self.revert(dir, &changes).await && self.state(dir).await.is_ok_and(|s| s == before);
        Ok(Undo { done, kept })
    }

    async fn revert(&self, dir: &Path, changes: &Changes) -> bool {
        if !changes.tracked.is_empty() {
            let mut args = vec!["checkout", "HEAD", "--"];
            args.extend(changes.tracked.iter().map(String::as_str));
            if self.raw(dir, &args).await.code != 0 {
                return false;
            }
        }
        for p in &changes.untracked {
            let full = dir.join(p);
            let _ = if full.is_dir() && !full.is_symlink() {
                std::fs::remove_dir_all(&full)
            } else {
                std::fs::remove_file(&full)
            };
        }
        true
    }

    /// Puts a snapshot on a branch the person can find.
    pub(super) async fn keep_on_branch(
        &self,
        task_id: &str,
        repo: &Path,
        sha: &str,
    ) -> Result<String, CaptainError> {
        let short = sha.get(..8).unwrap_or(sha);
        let branch = format!("{}-saved-{short}", branch_of(task_id));
        self.g(repo, &["update-ref", &format!("refs/heads/{branch}"), sha])
            .await?;
        Ok(branch)
    }
}

/// The paths dirty in `now` that were clean in `before`; `None` when something else changed too.
fn changes_since(before: &str, now: &str) -> Option<Changes> {
    let mut was = before.split('\n');
    let mut is = now.split('\n');
    if was.next() != is.next() {
        return None;
    }
    let was: Vec<&str> = was.filter(|l| !l.is_empty()).collect();
    let path_of = |line: &str| -> String {
        line.get(3..)
            .unwrap_or("")
            .split('\t')
            .next()
            .unwrap_or("")
            .to_owned()
    };
    let dirty_before: HashSet<String> = was.iter().map(|l| path_of(l)).collect();
    let mut out = Changes::default();
    for line in is.filter(|l| !l.is_empty() && !was.contains(l)) {
        let p = path_of(line);
        // A rename, a path dirty before, or one outside the tree: not ours to undo.
        if p.contains(" -> ")
            || p.starts_with('"')
            || dirty_before.contains(&p)
            || p.starts_with("..")
        {
            return None;
        }
        if line.starts_with("??") {
            out.untracked.push(p);
        } else {
            out.tracked.push(p);
        }
    }
    Some(out)
}

#[cfg(test)]
#[allow(clippy::many_single_char_names)]
mod tests;
