//! `task.pushToPr` (1.92): a task that is to change the person's own open PR puts its commits on that
//! PR's branch. An agent could not: `git push` with a `:` is refused, and the plain form needs a
//! local branch of that name, which is the person's. They had to push the commit over by hand (real
//! Claude, 12/26).
//!
//! The limits are code, not a prompt: only a PR the person's own words name, never the default
//! branch or a fork, never forced, and never over commits that came there meanwhile.

mod named;
mod pushed;

use std::path::Path;

use captain_adapters::ReplyLanguage;
use captain_core::{Task, TaskIntent};
use captain_protocol::{CaptainError, ErrorCode};
use serde::{Deserialize, Serialize};

use super::theirs::TRIES;
use super::{ShipTrees, gh_read};
use crate::domains::app_language::{answer_in, app_language};
use crate::domains::captain::service::pr_solved::is_to_be_solved;
use crate::domains::git::cmd::git;
use crate::domains::git::send_back::logged;
use crate::domains::git::worktrees::{Theirs, is_task_branch};
use crate::domains::subscriptions::pr_links::{PrLinks, prs_in, record_pr};
use crate::run_control::short_id;
use named::is_named;
pub use pushed::went_by_us;

/// In the note about the PR a task's commits went to; shipping finds that PR by it.
const WENT: &str = "its commits went there, as the person asked";
const MOVED: &str = "somebody pushed to";

#[derive(Debug, Deserialize)]
pub struct Params {
    pub id: String,
    pub url: String,
}

#[derive(Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Outcome {
    pub url: String,
    pub branch: String,
    pub head_sha: String,
    pub pushed: bool,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Open {
    url: String,
    head_ref_name: String,
    #[serde(default)]
    is_cross_repository: bool,
}

/// How the PR's branch and the task's stand to each other.
#[derive(Debug, PartialEq, Eq)]
enum Stand {
    /// The PR has all of the task's commits.
    There,
    /// The task's branch has all of the PR's, and more.
    Ahead,
    /// The task never took the PR's commits in.
    Apart,
    /// It did, and others came to the PR since.
    Moved,
}

fn refuse(code: ErrorCode, message: impl Into<String>, hint: impl Into<String>) -> CaptainError {
    CaptainError::new(code, message).with_hint(hint)
}

/// `zh`: the person reads Chinese. Under a Chinese question the buttons stood in English, as the hint
/// had them (real Claude, 12/26).
fn ask_them(number: &str, why: &str, zh: bool) -> String {
    let (yes, no) = if zh {
        (format!("推到 #{number}"), "另开一个 PR")
    } else {
        (format!("Push them to #{number}"), "Open a PR of its own")
    };
    format!(
        "{why}. Ask with `capi ask create \"<that, and whether your commits may go to #{number}>\" --options \"{yes}\" --options \"{no}\"` (in the person's language, the number in both the question and the yes), and run this again only after their yes"
    )
}

impl ShipTrees {
    pub(super) async fn push_to_pr(&self, p: &Params) -> Result<Outcome, CaptainError> {
        let task = self.store.query(|c| c.task_get(&p.id))?.task.task;
        let Some((key, url)) = prs_in(&p.url).into_iter().next() else {
            return Err(CaptainError::new(
                ErrorCode::Validation,
                "give the PR's full URL, https://github.com/<owner>/<repo>/pull/<number>",
            ));
        };
        let id = short_id(&task.id);
        if task.parent_id.is_some() && !self.worktrees.is_pr_unit(&task)? {
            return Err(refuse(
                ErrorCode::Validation,
                format!("{id} is a subtask: its work goes into its parent task"),
                "commit and hand it over; the top-level task's leader pushes to the PR once every part is in",
            ));
        }
        if matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled) {
            return Err(refuse(
                ErrorCode::Validation,
                format!("{id} is finished"),
                "reopen the task to change it",
            ));
        }
        let Some(rec) = self.store.query(|c| c.worktree_for_task(&task.id))? else {
            return Err(refuse(
                ErrorCode::Validation,
                format!("{id} has no branch"),
                "only a task that ran in a repository has one",
            ));
        };
        let number = url.rsplit('/').next().unwrap_or_default();
        let repo_p = Path::new(&rec.repo);
        let words = self.store.query(|c| c.persons_words(&task.id))?;
        let zh = self.in_chinese(&task);
        let named = is_named(&words, &url);
        if !named && !self.only_solves(&task, repo_p, &url).await? {
            return Err(refuse(
                ErrorCode::Forbidden,
                format!("nothing the person said for this task names #{number} as a PR to change"),
                ask_them(
                    number,
                    "What an agent wrote does not count, nor does the PR itself",
                    zh,
                ),
            ));
        }
        let pr = self.open_there(repo_p, &url).await?;
        let branch = pr.head_ref_name.as_str();
        if pr.is_cross_repository {
            return Err(refuse(
                ErrorCode::Conflict,
                format!("#{number} comes from a fork, where Quoll does not push"),
                ask_them(number, "Say so, and offer a PR of its own instead", zh),
            ));
        }
        if is_task_branch(branch) {
            return Err(refuse(
                ErrorCode::Conflict,
                format!("#{number} is the PR of a Quoll task ({branch})"),
                "its own task changes it: for yours, `capi task pr <task>` opens or updates its PR",
            ));
        }
        let default = self.worktrees.default_branch(repo_p).await;
        if branch == default || ["main", "master"].contains(&branch) {
            return Err(refuse(
                ErrorCode::Forbidden,
                format!("#{number} goes out from {branch} itself: Quoll never pushes there"),
                ask_them(number, "Say so, and offer a PR of its own instead", zh),
            ));
        }
        let pushed = self
            .push_there(&task, repo_p, branch, &default, number)
            .await?;
        let links = PrLinks::new(std::sync::Arc::clone(&self.store), None);
        // Attached for another reason before, it has no note yet that says so.
        if !links.attach(&task.id, &key, &url, WENT)? && self.went_to(&task.id)?.is_none() {
            self.note(&task.id, format!("PR attached ({WENT}): {url}"))?;
        }
        tracing::info!(
            task = task.id,
            url,
            pushed = pushed.1,
            "a task's commits went to an open PR"
        );
        Ok(Outcome {
            url: pr.url,
            branch: pr.head_ref_name,
            head_sha: pushed.0,
            pushed: pushed.1,
        })
    }

    fn in_chinese(&self, task: &Task) -> bool {
        let read = app_language(&self.rt.config.home);
        answer_in(&format!("{}\n{}", task.title, task.brief), read) == ReplyLanguage::Zh
    }

    /// Whether the person ordered the merge of the PR at `url` with its conflicts solved, and all that
    /// `task` has beside that PR and the default branch are merges.
    async fn only_solves(
        &self,
        task: &Task,
        repo_p: &Path,
        url: &str,
    ) -> Result<bool, CaptainError> {
        let (home, now) = (&self.rt.config.home, self.rt.clock.now_ms());
        if !self.store.query(|c| is_to_be_solved(home, c, url, now))? {
            return Ok(false);
        }
        let pr = match self.open_there(repo_p, url).await {
            Ok(pr) if !pr.is_cross_repository => pr,
            Err(e) if e.body.code != ErrorCode::NotFound => return Err(e),
            _ => return Ok(false),
        };
        let theirs = self
            .worktrees
            .fetch_branch(repo_p, &pr.head_ref_name)
            .await?;
        let default = self.worktrees.default_branch(repo_p).await;
        let main = self.worktrees.fetch_branch(repo_p, &default).await?;
        let mine = format!("refs/heads/{}", self.worktrees.branch_of(&task.id));
        let args = [
            "rev-list",
            "--no-merges",
            "--count",
            &mine,
            "--not",
            &theirs,
            &main,
        ];
        let opts = self.worktrees.git_options(repo_p);
        let own = Box::pin(git(repo_p, &args, &opts)).await;
        Ok(own.code == 0 && own.stdout.trim() == "0")
    }

    /// The PR the task's commits went to with [`Self::push_to_pr`].
    fn went_to(&self, task_id: &str) -> Result<Option<String>, CaptainError> {
        let notes = logged(&self.store, task_id)?;
        let last = notes.iter().rev().find(|t| t.contains(WENT));
        Ok(last.and_then(|t| Some(prs_in(t).into_iter().next()?.1)))
    }

    /// A finished task's commits since its last push go to that PR too: it got a second one with the
    /// person's own commits in it when its agent did not run the command again (12/26). `true` when
    /// the task needs no PR of its own.
    pub(super) async fn went_there(
        &self,
        task: &Task,
        repo_p: &Path,
        branch: &str,
    ) -> Result<bool, CaptainError> {
        let Some(url) = self.went_to(&task.id)? else {
            return Ok(false);
        };
        // They may have said since to leave it alone.
        let named = is_named(&self.store.query(|c| c.persons_words(&task.id))?, &url);
        if !named && !self.only_solves(task, repo_p, &url).await? {
            return self.ended_with_it(task, repo_p, branch, &url).await;
        }
        let pr = match self.open_there(repo_p, &url).await {
            Ok(pr) => pr,
            Err(e) if e.body.code == ErrorCode::NotFound => {
                return self.ended_with_it(task, repo_p, branch, &url).await;
            }
            Err(e) => return Err(e),
        };
        let theirs = &pr.head_ref_name;
        let default = self.worktrees.default_branch(repo_p).await;
        let number = url.rsplit('/').next().unwrap_or_default();
        let to = (theirs.as_str(), default.as_str(), number);
        match self.push_onto(task, repo_p, branch, to).await {
            Ok(Some(files)) => {
                self.conflicting(task, repo_p, (branch, theirs), &files)
                    .await?;
            }
            Ok(None) => {
                record_pr(&self.store, &task.id, &url);
                self.note(
                    &task.id,
                    format!("{branch} gets no PR of its own: its work is on {url}."),
                )?;
            }
            // Trying again only meets the same commits.
            Err(e) if e.body.message.starts_with(MOVED) => self.ask_offering(
                task,
                &format!(
                    "The task's latest commits are not on {url} yet: {MOVED} {theirs} meanwhile, and the two do not go together by themselves. Nothing is lost: they are on {branch} here. Reopen the task and say what to keep."
                ),
                &[],
            )?,
            Err(e) => self.not_sent(
                task,
                &format!("The task's latest commits are not on {url} yet. {}", e.body.message),
            )?,
        }
        Ok(true)
    }

    /// Puts the finished `task`'s commits on `theirs`, the branch of the person's PR, with whatever
    /// somebody pushed there meanwhile merged in. That was a card with git commands, though nothing
    /// was in doubt (real Claude, 12/26). The files that conflict, when some do.
    async fn push_onto(
        &self,
        task: &Task,
        repo_p: &Path,
        branch: &str,
        (theirs, default, number): (&str, &str, &str),
    ) -> Result<Option<Vec<String>>, CaptainError> {
        let mut tries = 0;
        loop {
            let pushed = self.push_there(task, repo_p, theirs, default, number);
            let Err(e) = pushed.await else {
                return Ok(None);
            };
            tries += 1;
            if tries > TRIES || !e.body.message.starts_with(MOVED) {
                return Err(e);
            }
            match self.worktrees.take_from(repo_p, task, theirs).await? {
                Theirs::Merged(n) => self.note(
                    &task.id,
                    format!(
                        "Somebody pushed {n} commit(s) to {theirs} on origin: merged them into {branch}. They were not verified."
                    ),
                )?,
                Theirs::Conflicts(files) => return Ok(Some(files)),
                _ => return Err(e),
            }
        }
    }

    /// The open PR at `url`, when it is one of the repository at `repo_p`.
    async fn open_there(&self, repo_p: &Path, url: &str) -> Result<Open, CaptainError> {
        let args = [
            "pr",
            "list",
            "--state",
            "open",
            "--json",
            "url,headRefName,isCrossRepository",
            "--limit",
            "200",
        ];
        let found = gh_read::about_named(&args, &self.gh(repo_p).await).await?;
        let open: Vec<Open> = serde_json::from_str(&found).unwrap_or_default();
        open.into_iter().find(|p| p.url == url).ok_or_else(|| {
            refuse(
                ErrorCode::NotFound,
                format!("{url} is no open PR of this task's repository"),
                "`capi source pr <url> --json` says how it stands; a merged or closed one takes no more commits, so the task gets a PR of its own",
            )
        })
    }

    async fn push_there(
        &self,
        task: &Task,
        repo_p: &Path,
        branch: &str,
        default: &str,
        number: &str,
    ) -> Result<(String, bool), CaptainError> {
        let mine = format!("refs/heads/{}", self.worktrees.branch_of(&task.id));
        let theirs = self.worktrees.fetch_branch(repo_p, branch).await?;
        let sha = self.commit_at(repo_p, &mine).await?;
        let there = self.commit_at(repo_p, &theirs).await?;
        let moved = || {
            refuse(
                ErrorCode::Conflict,
                format!("{MOVED} {branch} since this task took it in: nothing was pushed"),
                ask_them(
                    number,
                    &format!(
                        "Look at what is new there (`git log HEAD..{there}`) and name it, with who made it"
                    ),
                    self.in_chinese(task),
                ),
            )
        };
        match self.stand(repo_p, &sha, &there, default).await? {
            Stand::There => return Ok((there, false)),
            Stand::Ahead => {}
            Stand::Apart => {
                return Err(refuse(
                    ErrorCode::Conflict,
                    format!(
                        "this task's branch does not have the commits of #{number} yet: nothing was pushed"
                    ),
                    format!(
                        "in the task's worktree run `git merge {there}`, check the result, then run this again"
                    ),
                ));
            }
            Stand::Moved if self.worktrees.lost_there(repo_p, &mine, &theirs).await => {
                return Err(moved());
            }
            Stand::Moved => {
                return Err(refuse(
                    ErrorCode::Conflict,
                    format!("{MOVED} {branch} since this task took it in: nothing was pushed"),
                    format!(
                        "in the task's worktree run `git merge {there}`, check that both still work, then run this again. No need to ask the person: nobody's commits are lost. Ask only when the two sides contradict each other"
                    ),
                ));
            }
        }
        self.upload_lfs(repo_p, &self.worktrees.branch_of(&task.id))
            .await
            .map_err(|why| CaptainError::new(ErrorCode::Conflict, why))?;
        let out = self.worktrees.push_commit(repo_p, &sha, branch).await;
        if out.code == 0 {
            pushed::record(&self.rt.config.home, &sha, self.rt.clock.now_ms());
            return Ok((sha, true));
        }
        let why = out.stderr.trim();
        // Between the look and the push.
        if why.contains("fetch first") || why.contains("non-fast-forward") {
            return Err(moved());
        }
        Err(refuse(
            ErrorCode::Conflict,
            format!("Could not push to {branch}: {why}"),
            super::open_pr::push_hint(why),
        ))
    }

    async fn commit_at(&self, repo_p: &Path, name: &str) -> Result<String, CaptainError> {
        let opts = self.worktrees.git_options(repo_p);
        let out = Box::pin(git(repo_p, &["rev-parse", "--verify", name], &opts)).await;
        if out.code == 0 {
            return Ok(out.stdout.trim().to_owned());
        }
        let why = format!("{name} could not be read: {}", out.stderr.trim());
        Err(CaptainError::new(ErrorCode::Internal, why))
    }

    async fn stand(
        &self,
        repo_p: &Path,
        mine: &str,
        theirs: &str,
        default: &str,
    ) -> Result<Stand, CaptainError> {
        let opts = self.worktrees.git_options(repo_p);
        let within = async |a: &str, b: &str| {
            let args = ["merge-base", "--is-ancestor", a, b];
            Box::pin(git(repo_p, &args, &opts)).await.code == 0
        };
        if within(mine, theirs).await {
            return Ok(Stand::There);
        }
        if within(theirs, mine).await {
            return Ok(Stand::Ahead);
        }
        let base = Box::pin(git(repo_p, &["merge-base", mine, theirs], &opts)).await;
        let base = base.stdout.trim();
        let main = self.worktrees.fetch_branch(repo_p, default).await?;
        // What both have is on the default branch: the task never took in what is the PR's own.
        if base.is_empty() || within(base, &main).await {
            return Ok(Stand::Apart);
        }
        Ok(Stand::Moved)
    }
}
