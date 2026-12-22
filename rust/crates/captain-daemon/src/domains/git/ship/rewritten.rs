//! The person may rewrite the default branch while a task runs: amend away a commit with a secret
//! in it, or reset to before it. The task's branch still has that commit, so merging the branch
//! brings it and its files back without a word (exploratory G22, 12/22). Landing stops with a card
//! instead. Captain does not rebase the task itself: that can conflict, and it rewrites commits
//! the task's history names.

use std::collections::HashSet;
use std::path::Path;

use captain_core::Task;
use captain_protocol::CaptainError;

use super::ShipTrees;
use super::landing::LANDED_NOTE;
use crate::domains::git::cmd::{git, git_ok};
use crate::domains::git::land::{git_in, kept, no_host};
use crate::domains::git::send_back::logged;

/// Commits named on the card.
const SHOWN: usize = 5;

impl ShipTrees {
    /// What to ask the person when `branch` holds commits that were on `base` and no longer are.
    pub(super) async fn rewritten(
        &self,
        task: &Task,
        repo: &Path,
        branch: &str,
        base: &str,
    ) -> Result<Option<String>, CaptainError> {
        let Some(rec) = self.store.query(|c| c.worktree_for_task(&task.id))? else {
            return Ok(None);
        };
        let opts = self.worktrees.git_options(repo);
        let (tip, without) = (
            format!("refs/heads/{branch}"),
            format!("^refs/heads/{base}"),
        );
        // Children before their parents.
        let new = ["rev-list", "--topo-order", &tip, &without];
        let new = Box::pin(git_ok(repo, &new, &opts)).await?;
        // Everywhere `base` has been: a worker may have merged a later state of it than the one
        // the task started from. Empty where the repository keeps no reflog.
        let main = format!("refs/heads/{base}");
        let been = ["log", "-g", "--format=%H %gs", &main];
        let been = Box::pin(git(repo, &been, &opts)).await;

        // This task's own work was on `base` too if its landing was undone; that may come back.
        let by_hand = format!("merge {branch}:");
        let (mut was, mut own) = (HashSet::from([rec.base_sha.as_str()]), HashSet::new());
        for (sha, why) in been.stdout.lines().filter_map(|l| l.split_once(' ')) {
            was.insert(sha);
            if why.starts_with(&by_hand) {
                own.insert(sha);
            }
        }
        own.extend(rec.merged_sha.as_deref());
        let notes = logged(&self.store, &task.id)?;
        let landed: Vec<&str> = notes.iter().filter_map(|n| landed_sha(n)).collect();
        let mine = |sha: &str| own.contains(sha) || landed.iter().any(|l| sha.starts_with(l));

        let dropped: Vec<&str> = new
            .lines()
            .filter(|sha| was.contains(sha) && !mine(sha))
            .collect();
        let Some(last) = dropped.first() else {
            return Ok(None);
        };
        let back = [
            "log",
            "--topo-order",
            "--format=%H %h \"%s\"",
            last,
            &without,
        ];
        let back = Box::pin(git_ok(repo, &back, &opts)).await?;
        let back: Vec<(&str, &str)> = back.lines().filter_map(|l| l.split_once(' ')).collect();
        let mut names: Vec<&str> = back.iter().take(SHOWN).map(|(_, name)| *name).collect();
        let more = format!("{} more", back.len().saturating_sub(SHOWN));
        if back.len() > SHOWN {
            names.push(&more);
        }
        // One rebase leaves them all behind only if they are one line of history.
        let one_line = dropped.iter().all(|d| back.iter().any(|(sha, _)| sha == d));
        // An edited message, or a rebase onto what someone else pushed, drops commits but not their
        // changes: everyday work, and nothing for the merge to bring back (exploratory G34).
        let tips = if one_line { &dropped[..1] } else { &dropped };
        let mut adds = false;
        for old in tips {
            adds = adds || self.brings_back(repo, old, &main).await;
        }
        if !adds {
            return Ok(None);
        }
        let how = if one_line {
            let place = self.worktrees.place(&task.id).await?;
            // The rebase makes the merge a fast-forward, where git can keep ignored files safe.
            format!(
                "To land only the task's own commits, run: {} rebase --onto {base} {} && {repo} switch {base} && {repo} merge --ff-only --no-overwrite-ignore {branch}",
                git_in(Path::new(place.path())),
                last.get(..12).unwrap_or(last),
                repo = git_in(repo),
            )
        } else {
            format!(
                "Captain cannot tell the task's own commits apart here: pick them onto {base} by hand."
            )
        };
        Ok(Some(format!(
            "{} {base} was rewritten while the task ran. Its branch still has commits that are no longer in {base}, and merging would bring them back: {}. {} {how}",
            no_host(base),
            names.join(", "),
            kept(branch, base),
        )))
    }

    /// Whether merging `old` into `main` would change anything there.
    async fn brings_back(&self, repo: &Path, old: &str, main: &str) -> bool {
        let opts = self.worktrees.git_options(repo);
        let merged = ["merge-tree", "--write-tree", main, old];
        let merged = Box::pin(git(repo, &merged, &opts)).await;
        if merged.code == 0 {
            let tree = format!("{main}^{{tree}}");
            let now = Box::pin(git(repo, &["rev-parse", &tree], &opts)).await;
            return now.code != 0 || merged.stdout.trim() != now.stdout.trim();
        }
        // They conflict (main went on in the same lines), or git is older than 2.38: then each old
        // commit must be in main under another name.
        let same = Box::pin(git(repo, &["cherry", main, old], &opts)).await;
        same.code != 0 || same.stdout.lines().any(|l| !l.starts_with('-'))
    }
}

/// The commit a landing's note says the default branch moved to (`land.rs`), shortened.
fn landed_sha(note: &str) -> Option<&str> {
    note.strip_prefix(LANDED_NOTE)?
        .split_once(" → ")?
        .1
        .get(..7)
}

#[cfg(test)]
#[path = "rewritten_tests.rs"]
mod tests;
