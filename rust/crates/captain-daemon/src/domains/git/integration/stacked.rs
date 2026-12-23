//! A subtask with its own PR changed again after others were stacked on it, and no longer merges
//! with them. Their order is known, so there is nothing to decide: those on top take the change
//! in, and the PR below stays free of their work.

use std::path::Path;

use captain_core::{Task, TaskIntent};
use captain_protocol::CaptainError;

use super::{CONFLICT_NOTE, Integration, MAX_CONFLICT_FIXES};
use crate::domains::git::send_back::SendBack;
use crate::domains::git::ship::again::delivered;
use crate::domains::git::worktrees::{MergeProblem, branch_of};
use crate::run_control::short_id;

impl Integration {
    /// Sends the upper one of every stacked pair `p` is in back to its agent. `false`: there is
    /// none, or their agents tried often enough.
    pub(super) async fn send_back_stacked(&self, p: &MergeProblem) -> Result<bool, CaptainError> {
        let Some(repo) = self.store.query(|c| c.worktree_for_task(&p.task_id))? else {
            return Ok(false);
        };
        let repo = Path::new(&repo.repo);
        // Telling takes a while, and an agent may have been faster.
        if self.worktrees.taken_in(repo, p).await? {
            return Ok(true);
        }
        // Merged on GitHub: nothing to order any more, and those that conflict with it there are
        // looked after there.
        if delivered(&self.worktrees, repo, &p.branch).await {
            return Ok(true);
        }
        let task = self.store.query(|c| c.task_get(&p.task_id))?.task.task;
        // What it is stacked on moved, or it did itself under others. In both cases the upper one
        // takes in the lower one's branch.
        let mut pairs = Vec::new();
        for lower in self.worktrees.stacked_on(repo, &task).await? {
            let below = branch_of(&lower.id);
            if !self.worktrees.contains(repo, &p.branch, &below).await {
                pairs.push((task.clone(), below));
            }
        }
        if pairs.is_empty() {
            for upper in self.worktrees.stacked_above(repo, &p.task_id).await? {
                pairs.push((upper, p.branch.clone()));
            }
        }
        // One whose PR is merged is finished: taking the change in would open another PR for it, with
        // this one's work inside.
        let mut open = Vec::new();
        let any = !pairs.is_empty();
        for (upper, below) in pairs {
            if !delivered(&self.worktrees, repo, &branch_of(&upper.id)).await {
                open.push((upper, below));
            }
        }
        let mut all = true;
        for (upper, below) in &open {
            // One that is open is merged again when it finishes, and this looked at again. One
            // that waits for two others was sent back for the first.
            let now = self.store.query(|c| c.task_get(&upper.id))?.task.task;
            if now.intent != TaskIntent::Done {
                continue;
            }
            let tries = self.conflict_fixes(&now.id)?;
            if tries >= MAX_CONFLICT_FIXES {
                all = false;
                continue;
            }
            let log = format!(
                "{CONFLICT_NOTE} {below} changed under it and no longer merges with it ({}); sent back to a worker to resolve ({} of {MAX_CONFLICT_FIXES})",
                p.conflicts.join(", "),
                tries + 1
            );
            let back = SendBack {
                rt: &self.rt,
                store: &self.store,
                stop_wait: self.stop_wait,
            };
            let run = back.send(&now, log, &note(&now, below, p)).await?;
            tracing::info!(
                task = now.id,
                below,
                run = run.id,
                "stacked subtask sent back to a worker"
            );
        }
        Ok(all && any)
    }

    /// What the card about `p` says to do: the usual advice, ordering the two, only fits subtasks
    /// that are not in order yet.
    pub(super) fn advice(&self, p: &MergeProblem, above: &[Task]) -> String {
        let short = short_id(&p.task_id);
        let Some(upper) = above.first() else {
            return format!(
                "Whichever of the two PRs merges second will conflict on GitHub. Pick which goes first, record it (`capi task block <first> {short}`), reopen this one (`capi task set {short} --intent todo --expect-version <v>`) and tell its worker to merge the first one's branch into its own and resolve the conflict; its PR then contains both."
            );
        };
        let up = short_id(&upper.id);
        let tried = self.conflict_fixes(&upper.id).unwrap_or_default();
        format!(
            "\"{}\" is stacked on it and lacks its latest change; a worker already tried to take that in {tried} time(s). Reopen \"{}\" (`capi task set {up} --intent todo --expect-version <v>`) and tell its worker to merge {} into its own branch, with what to keep. This one needs no change.",
            upper.title, upper.title, p.branch
        )
    }
}

fn note(task: &Task, below: &str, p: &MergeProblem) -> String {
    let mine = branch_of(&task.id);
    format!(
        "[captain] Task {} \"{}\" was done, but the subtask its PR is stacked on changed since, and the two no longer merge. Conflicts in: {}. The task is open again; resolving this is your job.\n\
         1. In this directory run `git merge {below}`. If git says it is up to date, somebody resolved it already: go to 3.\n\
         2. Fix every conflicted file so both sides' work survives (see what changed with `git log {mine}..{below}` and `git diff {mine}...{below}`), remove the markers, `git add` the files and `git commit --no-edit`. Never `git merge --abort` and leave it. Merge no other branch: this task has its own PR.\n\
         3. Run the task's checks again, log evidence, and hand it over: `capi task set {} --intent verify --expect-version <version from capi task get>`. Captain updates the PR when it is done.\n\
         Ask (`capi ask create`) only if the two sides truly contradict each other and you cannot tell which one is right.",
        short_id(&task.id),
        task.title,
        p.conflicts.join(", "),
        task.id
    )
}
