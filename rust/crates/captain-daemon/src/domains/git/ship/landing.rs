//! Landing a finished tree on the default branch where there is no PR host (`land.rs`), when
//! several finish together (exploratory X6, 12/22): the second one's branch was cut before the
//! first landed, so a fast-forward alone was refused and the person had to merge every task but
//! one, also when they touched different files.
//!
//! Landings in one repository take turns. In its turn a tree's branch gets the default branch
//! merged in; if that brought anything, the repository's verify commands run again on the result;
//! then the default branch moves to it. Holding the turn all the way is what keeps it from looping:
//! no other tree lands in between. The verifier agent does not judge again: its verdict on this
//! tree's work stands, and with it in the turn every landing would wait minutes for the one before.
//! A conflict, or a command that now fails, goes back to the tree's agent, whose work is verified
//! again before it comes back here.

use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use captain_core::domains::worktrees::MergedParams;
use captain_core::{RunRole, Task, TaskIntent};
use captain_protocol::CaptainError;

use super::ShipTrees;
use super::other_captain;
use super::retry::RETRY;
use super::unverified::MERGE;
use crate::domains::git::cmd::git_ok;
use crate::domains::git::land::{
    LANDED_NOTE, Landing, by_hand, checkout_on, kept, land, no_host, ready,
};
use crate::domains::git::send_back::{SendBack, after_conflict, logged};
use crate::domains::git::worktrees::{CatchUp, lock_for};
use crate::domains::verify::service::worker_jail;
use crate::domains::verify::shell::{CommandResult, shell_command};
use crate::domains::workspace_config;
use crate::run_control::short_id;

/// How often a tree goes back to its agent before the person is asked. Each time means that other
/// work landed first, so more than a subtask gets (`integration::MAX_CONFLICT_FIXES`).
const MAX_FIXES: usize = 3;
/// Starts the note of each time; they are counted from the last landing on.
const BACK_NOTE: &str = "landing:";
/// Only commits made by hand can move the default branch during a turn.
const TRIES: usize = 3;
pub(super) const STOP_WAIT: Duration = Duration::from_secs(15);

/// Why a tree goes back to its agent.
enum Problem {
    Conflicts(Vec<String>),
    Failed(CommandResult),
}

impl ShipTrees {
    pub(super) async fn land_tree(
        &self,
        task: &Task,
        repo: &Path,
        branch: &str,
        base: &str,
    ) -> Result<(), CaptainError> {
        let repo = &checkout_on(&self.worktrees, repo, base).await;
        let turn = lock_for(&self.landing, &repo.display().to_string());
        let held = turn.lock().await;
        let common = self.worktrees.common_dir(repo).await;
        let alone = other_captain::turn(common.as_deref()).await;
        let out = self.land_in_turn(task, repo, branch, base).await;
        drop((alone, held));
        let Some(problem) = out? else {
            return Ok(());
        };
        self.back_to_agent(task, repo, branch, base, problem).await
    }

    /// Lands the tree or asks the person; a problem for its agent is returned.
    async fn land_in_turn(
        &self,
        task: &Task,
        repo: &Path,
        branch: &str,
        base: &str,
    ) -> Result<Option<Problem>, CaptainError> {
        let mut checked = None;
        for _ in 0..TRIES {
            // Before `rewritten`, which would take another tree's commits for ones that were on main.
            if let Some(why) = self.borrowed(task, repo, branch, base).await? {
                self.ask(task, &why)?;
                return Ok(None);
            }
            // Before every other card: their plain merge would bring the commits back too.
            if let Some(why) = self.rewritten(task, repo, branch, base).await? {
                self.ask(task, &why)?;
                return Ok(None);
            }
            // Before anything is merged or run for nothing.
            if let Err(why) = ready(&self.worktrees, repo, branch, base).await {
                self.ask(task, &why)?;
                return Ok(None);
            }
            let caught_up = self.worktrees.catch_up(&task.id).await?;
            let tip = format!("refs/heads/{branch}");
            let opts = self.worktrees.git_options(repo);
            let tip = Box::pin(git_ok(repo, &["rev-parse", &tip], &opts)).await?;
            match caught_up {
                None => {}
                Some(CatchUp::Merged(_)) => match self.commands_again(task, repo).await? {
                    Ok(ran) => checked = Some(ran),
                    Err(failed) => return Ok(Some(Problem::Failed(failed))),
                },
                Some(CatchUp::Conflicts(_, files)) if files.is_empty() => {
                    self.ask(
                        task,
                        &format!(
                            "{} git could not combine it with the other work that landed there first, and named no conflict. Files left uncommitted in the task's own directory are the usual cause. {} To merge it: {}",
                            no_host(base),
                            kept(branch, base),
                            by_hand(repo, branch)
                        ),
                    )?;
                    return Ok(None);
                }
                Some(CatchUp::Conflicts(_, files)) => return Ok(Some(Problem::Conflicts(files))),
            }
            // `tip` is what lands: a commit made from here on is not in it.
            if self.late(task, repo, tip.trim(), base, MERGE).await? {
                return Ok(None);
            }
            // Reopened while it waited or while the commands ran: it lands when it is done again.
            if self.current(task)?.intent != TaskIntent::Done {
                tracing::info!(task = task.id, "not landed: the task is open again");
                return Ok(None);
            }
            // The commands take minutes, and a reset to an older commit still fast-forwards.
            if let Some(why) = self.rewritten(task, repo, branch, base).await? {
                self.ask(task, &why)?;
                return Ok(None);
            }
            self.landing_now(task, repo, base, tip.trim()).await?;
            match land(&self.worktrees, repo, branch, tip.trim(), base).await {
                Landing::Merged(note, sha) => {
                    self.landed(task, note, sha, base, checked.as_deref())?;
                    return Ok(None);
                }
                Landing::Moved => {
                    if !self.can_catch_up(task, repo, branch, base).await? {
                        return Ok(None);
                    }
                }
                Landing::Blocked(why) => {
                    self.ask(task, &why)?;
                    return Ok(None);
                }
            }
        }
        self.ask(
            task,
            &format!(
                "{} {base} kept getting new commits while Quoll was merging. {} To merge it: {}",
                no_host(base),
                kept(branch, base),
                by_hand(repo, branch)
            ),
        )?;
        Ok(None)
    }

    /// Whether the tree has a folder to bring its branch up to date in; makes one that is missing.
    /// An archive while the tree waited for its turn took it away, and the card then blamed new
    /// commits on the default branch (exploratory I58, 12/23). `false`: the person is asked.
    async fn can_catch_up(
        &self,
        task: &Task,
        repo: &Path,
        branch: &str,
        base: &str,
    ) -> Result<bool, CaptainError> {
        if self.current(task)?.archived_at.is_none() {
            self.worktrees.ensure(&task.id).await?;
            return Ok(true);
        }
        self.ask(
            task,
            &format!(
                "{} the task was archived before its turn came, and other work landed on {base} first. Quoll merges it once the task is unarchived and you choose Try again. {} To merge it: {}",
                no_host(base),
                kept(branch, base),
                by_hand(repo, branch)
            ),
        )?;
        Ok(false)
    }

    pub(super) fn current(&self, task: &Task) -> Result<Task, CaptainError> {
        Ok(self.store.query(|c| c.task_get(&task.id))?.task.task)
    }

    pub(super) fn landed(
        &self,
        task: &Task,
        mut note: String,
        sha: String,
        base: &str,
        checked: Option<&[String]>,
    ) -> Result<(), CaptainError> {
        if let Some(ran) = checked {
            let check = if ran.is_empty() {
                "nothing was run on the two together, as this repository has no verify commands"
                    .to_owned()
            } else {
                format!("the verify commands passed again ({})", ran.join(", "))
            };
            let _ = write!(
                note,
                ". Other work had landed on {base} first: merged it into the branch, and {check}"
            );
        }
        // The branch is on the default branch now, as a merge into a parent records (a trial
        // re-pick checks this before it swaps the branch).
        let p = MergedParams {
            task_id: task.id.clone(),
            merged_sha: sha,
        };
        self.store
            .command_as("system", |c, ctx| c.worktree_merged(ctx, &p))?;
        self.note(&task.id, note)
    }

    /// The repository's verify commands in the tree's worktree: those that passed, or the first
    /// that failed.
    async fn commands_again(
        &self,
        task: &Task,
        repo: &Path,
    ) -> Result<Result<Vec<String>, CommandResult>, CaptainError> {
        let commands = workspace_config::checks_of(&self.rt.config, repo)?;
        if commands.is_empty() {
            return Ok(Ok(commands));
        }
        let place = self.worktrees.place(&task.id).await?;
        let cwd = Path::new(place.path());
        let jail = worker_jail(&self.rt.config, &self.worktrees, cwd).await;
        let timeout =
            Duration::from_secs_f64(self.rt.config.seconds("CAPTAIN_VERIFY_TIMEOUT_S", 600.0));
        for command in &commands {
            let r = shell_command(command, cwd, timeout, &jail).await;
            if !r.ok {
                return Ok(Err(r));
            }
        }
        Ok(Ok(commands))
    }

    async fn back_to_agent(
        &self,
        task: &Task,
        repo: &Path,
        branch: &str,
        base: &str,
        problem: Problem,
    ) -> Result<(), CaptainError> {
        let now = self.current(task)?;
        if now.intent != TaskIntent::Done || now.archived_at.is_some() {
            return Ok(());
        }
        let tries = self.fixes(&task.id)?;
        if tries < MAX_FIXES {
            let back = SendBack {
                rt: &self.rt,
                store: &self.store,
                stop_wait: STOP_WAIT,
            };
            let what = match &problem {
                Problem::Conflicts(files) => {
                    format!("{branch} conflicts with {base} in {}", files.join(", "))
                }
                Problem::Failed(r) => {
                    format!("`{}` fails once {base} is merged into {branch}", r.command)
                }
            };
            let log = format!(
                "{BACK_NOTE} {what}; sent back to its agent ({} of {MAX_FIXES})",
                tries + 1
            );
            let note = agent_note(&now, back.role(&now)?, base, &problem);
            match back.send(&now, log, &note).await {
                Ok(run) => {
                    tracing::info!(task = task.id, run = run.id, what, "tree sent back to land");
                    return Ok(());
                }
                Err(e) => {
                    tracing::warn!(task = task.id, error = %e, "could not send a tree back to its agent");
                }
            }
        }
        let after = if tries > 0 {
            format!(" An agent already tried to fix it {tries} time(s).")
        } else {
            String::new()
        };
        // Trying again only meets the same conflict.
        let options: &[&str] = match problem {
            Problem::Conflicts(_) => &[],
            Problem::Failed(_) => &[RETRY],
        };
        let why = match problem {
            Problem::Conflicts(files) => format!(
                "it changes the same lines as other work that landed there first: conflicts in {}.{after} {} Reopen the task and say which side to keep, or merge it yourself: {}",
                files.join(", "),
                kept(branch, base),
                by_hand(repo, branch)
            ),
            Problem::Failed(r) => format!(
                "together with the other work that landed there first, `{}` fails.{after} {} Reopen the task and say what to do. The command said:\n{}",
                r.command,
                kept(branch, base),
                r.output
            ),
        };
        self.ask_offering(task, &format!("{} {why}", no_host(base)), options)
    }

    /// Times the tree went back to its agent since it last landed.
    fn fixes(&self, task_id: &str) -> Result<usize, CaptainError> {
        let mark = format!("note: {BACK_NOTE}");
        Ok(logged(&self.store, task_id)?
            .iter()
            .rev()
            .take_while(|t| !t.starts_with(LANDED_NOTE))
            .filter(|t| t.starts_with(&mark))
            .count())
    }
}

/// What the agent is told, and that fixing it is its job.
fn agent_note(task: &Task, role: RunRole, base: &str, problem: &Problem) -> String {
    // The full name: a tag called like the branch would be merged instead.
    let at = format!("refs/heads/{base}");
    let (what, fix) = match problem {
        Problem::Conflicts(files) => (
            format!(
                "its branch no longer merges into {base}: other work landed there first. Conflicts in: {}.",
                files.join(", ")
            ),
            format!(
                "Run `git merge {at}`, fix every conflicted file so both sides' work survives (see what landed with `git log HEAD..{at}` and `git diff HEAD...{at}`), remove the markers, `git add` the files and `git commit --no-edit`. Never `git merge --abort` and leave it."
            ),
        ),
        Problem::Failed(r) => (
            format!(
                "other work landed on {base} first, and with it merged into this branch (Quoll did that already) `{}` fails:\n{}\n",
                r.command, r.output
            ),
            format!(
                "Find what in the two pieces of work does not fit together, fix it here so that both keep working, run `{}` until it passes, and commit.",
                r.command
            ),
        ),
    };
    let id = &task.id;
    let job = if role == RunRole::Leader {
        format!(
            "Add one subtask for it (`capi task new <title> --parent {id} --phase draft …`, then `capi plan approve` the new one: this task is approved already) with this brief: \"{fix}\" Quoll starts it and has the task verified once it is done."
        )
    } else {
        let then = if matches!(problem, Problem::Conflicts(_)) {
            after_conflict(id)
        } else {
            format!(
                "Then run the task's checks again, log evidence, and hand it over: `capi task set {id} --intent verify --expect-version <version from capi task get>`."
            )
        };
        format!("{fix} {then}")
    };
    format!(
        "[capi] Task {} \"{}\" was done, but {what} The task is open again; resolving this is your job. {job} It is verified again and lands when it is done.\n\nAsk (`capi ask create`) only if the two sides truly contradict each other and you cannot tell which one is right.",
        short_id(id),
        task.title
    )
}

#[cfg(test)]
#[path = "landing_tests.rs"]
pub(super) mod tests;
