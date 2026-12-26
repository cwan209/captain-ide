//! A finished task whose branch on origin has commits the task lacks: somebody committed a review
//! suggestion, pressed "Update branch" or pushed a fix to its PR (exploratory MR1, 12/23). The push
//! was refused, so the PR never got the finished work, and the card held git's own words only.
//! Added commits are merged in, by the task's agent when they conflict. A branch that somebody
//! rewrote is the person's to decide about, and nothing here ever forces a push.

use std::path::Path;

use captain_core::{RunRole, Task, TaskIntent};
use captain_protocol::CaptainError;

use super::ShipTrees;
use super::landing::STOP_WAIT;
use crate::domains::git::land::git_in;
use crate::domains::git::send_back::{SendBack, logged};
use crate::domains::git::worktrees::Theirs;
use crate::run_control::short_id;

/// Somebody can push again while the first push is merged in.
pub(super) const TRIES: usize = 3;
/// How often the agent gets such a conflict before the person is asked.
const MAX_FIXES: usize = 2;
/// Starts the note of each time.
const BACK_NOTE: &str = "pushed to its branch:";

/// Git's words for "origin has commits you lack", not for a protected branch or a refusing hook.
fn behind(why: &str) -> bool {
    why.contains("(fetch first)") || why.contains("(non-fast-forward)")
}

impl ShipTrees {
    /// Pushes a finished task's branch; `false` when that needs someone, who was told.
    pub(super) async fn pushed(
        &self,
        task: &Task,
        repo: &Path,
        branch: &str,
    ) -> Result<bool, CaptainError> {
        let mut why = String::new();
        for _ in 0..TRIES {
            match self.push_branch(repo, branch).await {
                Ok(()) => return Ok(true),
                Err(e) => why = e,
            }
            if !behind(&why) {
                break;
            }
            match self.worktrees.take_theirs(repo, task).await? {
                Theirs::Merged(n) => self.note(
                    &task.id,
                    format!(
                        "Somebody pushed {n} commit(s) to {branch} on origin: merged them in. They were not verified."
                    ),
                )?,
                Theirs::Own => self.note(
                    &task.id,
                    format!(
                        "The agent rewrote commits of {branch} that were on origin already. Nothing was forced: the new version goes on top of the earlier one."
                    ),
                )?,
                Theirs::Conflicts(files) => {
                    self.conflicting(task, repo, (branch, branch), &files)
                        .await?;
                    return Ok(false);
                }
                Theirs::Rewritten(now) => {
                    let remote = self.worktrees.remote_name(repo).await;
                    self.ask(task, &rewritten(repo, &remote, branch, &now))?;
                    return Ok(false);
                }
                Theirs::Busy(git) => {
                    why = format!(
                        "Could not push {branch} to origin: somebody pushed commits to it there, and they cannot be merged into the task's own directory: {git}"
                    );
                    break;
                }
                Theirs::Unknown => break,
            }
        }
        self.not_sent(task, &why)?;
        Ok(false)
    }

    /// `branch` is the task's own, `there` the one on origin that its commits go to.
    pub(super) async fn conflicting(
        &self,
        task: &Task,
        repo: &Path,
        (branch, there): (&str, &str),
        files: &[String],
    ) -> Result<(), CaptainError> {
        let now = self.store.query(|c| c.task_get(&task.id))?.task.task;
        if now.intent != TaskIntent::Done || now.archived_at.is_some() {
            return Ok(());
        }
        let files = files.join(", ");
        let mark = format!("note: {BACK_NOTE}");
        let tries = logged(&self.store, &task.id)?
            .iter()
            .filter(|t| t.starts_with(&mark))
            .count();
        if tries < MAX_FIXES {
            let back = SendBack {
                rt: &self.rt,
                store: &self.store,
                stop_wait: STOP_WAIT,
            };
            let log = format!(
                "{BACK_NOTE} somebody's commits on origin conflict with the task's in {files}; sent back to its agent ({} of {MAX_FIXES})",
                tries + 1
            );
            let theirs = self.worktrees.remote_ref(repo, there).await;
            let note = agent_note(&now, back.role(&now)?, (there, &theirs), &files);
            match back.send(&now, log, &note).await {
                Ok(_) => return Ok(()),
                Err(e) => {
                    tracing::warn!(task = task.id, error = %e, "could not send a task back to its agent");
                }
            }
        }
        // Trying again only meets the same conflict.
        self.ask_offering(
            task,
            &format!(
                "Could not push {branch} to {there} on origin: somebody pushed commits there that change the same lines, in {files}. Nothing is lost: the task's work is on {branch} here, theirs is on origin. Reopen the task and say which side to keep. To see theirs: {} log {branch}..{}/{there}",
                git_in(repo),
                self.worktrees.remote_name(repo).await
            ),
            &[],
        )
    }
}

fn rewritten(repo: &Path, remote: &str, branch: &str, now: &str) -> String {
    let git = git_in(repo);
    format!(
        "Could not push {branch} to origin: somebody rewrote that branch there (a force push), so commits Quoll had pushed are gone from it, and Quoll did not overwrite it. Nothing is lost: the task's version is on {branch} here, theirs is on origin. To keep theirs, dismiss this. To combine the two, reopen the task and say what to keep. To put the task's version in place of theirs: {git} push --force-with-lease={branch}:{now} {remote} {branch}"
    )
}

fn agent_note(task: &Task, role: RunRole, (there, theirs): (&str, &str), files: &str) -> String {
    let id = &task.id;
    let fix = format!(
        "Run `git merge {theirs}`, fix every conflicted file so that both sides' work survives (see theirs with `git log HEAD..{theirs}` and `git diff HEAD...{theirs}`), remove the markers, `git add` the files and `git commit --no-edit`. Theirs was made on purpose: do not undo it. Never `git merge --abort` and leave it, and never force a push."
    );
    let job = if role == RunRole::Leader {
        format!(
            "Add one subtask for it (`capi task new <title> --parent {id} --phase draft …`, then `capi plan approve` the new one: this task is approved already) with this brief: \"{fix}\""
        )
    } else {
        format!(
            "{fix} Then run the task's checks again, log evidence, and hand it over: `capi task set {id} --intent verify --expect-version <version from capi task get>`."
        )
    };
    format!(
        "[capi] Task {} \"{}\" was done, but somebody pushed commits to {there} on origin meanwhile, where its work goes, and they conflict with yours in: {files}. The task is open again; resolving this is your job. {job} Quoll pushes it when it is done.\n\nAsk (`capi ask create`) only if the two sides truly contradict each other and you cannot tell which one is right.",
        short_id(id),
        task.title
    )
}

#[cfg(test)]
#[path = "theirs_tests.rs"]
mod tests;
