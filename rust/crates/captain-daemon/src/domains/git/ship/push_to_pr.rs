//! `task.pushToPr` (1.92): a task that is to change the person's own open PR puts its commits on that
//! PR's branch. An agent could not: `git push` with a `:` is refused, and the plain form needs a
//! local branch of that name, which is the person's. They had to push the commit over by hand (real
//! Claude, 12/26).
//!
//! The limits are code, not a prompt: only a PR the person's own words name, never the default
//! branch or a fork, never forced, and never over commits that came there meanwhile.

use std::path::Path;
use std::sync::LazyLock;

use captain_core::{Task, TaskIntent};
use captain_protocol::{CaptainError, ErrorCode};
use regex::Regex;
use serde::{Deserialize, Serialize};

use super::{ShipTrees, gh_read};
use crate::domains::git::cmd::git;
use crate::domains::git::send_back::logged;
use crate::domains::git::worktrees::is_task_branch;
use crate::domains::subscriptions::pr_links::{PrLinks, prs_in, record_pr};
use crate::run_control::short_id;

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

fn regex(pattern: &str) -> Option<Regex> {
    Regex::new(pattern).ok()
}

static NAMED: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)https://([\w./-]+)/pull/(\d+)|(?:#|\bpr\s*#?)(\d+)"));
static NOT: LazyLock<Option<Regex>> =
    LazyLock::new(|| regex(r"(?i)\b(?:no|not|never|without|don['’]?t|leave)\b|不|别|勿|先放|等"));
/// What forbids it, wherever else the PR is named.
static HANDS_OFF: LazyLock<Option<Regex>> = LazyLock::new(|| {
    regex(concat!(
        r"(?i)\b(?:not|never|don['’]?t)\b.{0,20}\b(?:touch|change|edit|push|modify)\b|\bleave\b.{0,20}\balone\b|",
        r"(?:别|不要|不许|不能|不准|勿).{0,6}(?:动|改|推|碰)",
    ))
});

fn has(re: &LazyLock<Option<Regex>>, text: &str) -> bool {
    re.as_ref().is_some_and(|re| re.is_match(text))
}

/// Whether the person's `words` name the PR at `url` as one to work on. What they quote is not
/// theirs, and in doubt they do not: then they are asked.
fn is_named(words: &[String], url: &str) -> bool {
    let Some((repo, number)) = url
        .strip_prefix("https://")
        .and_then(|u| u.split_once("/pull/"))
    else {
        return false;
    };
    let names = |clause: &str| {
        NAMED.as_ref().is_some_and(|re| {
            re.captures_iter(clause).any(|c| match c.get(1) {
                Some(r) => r.as_str() == repo && c.get(2).is_some_and(|n| n.as_str() == number),
                None => c.get(3).is_some_and(|n| n.as_str() == number),
            })
        })
    };
    let own = words.iter().flat_map(|w| w.lines());
    let own = own.filter(|l| !l.trim_start().starts_with('>'));
    let clauses: Vec<&str> = own
        .flat_map(|l| l.split(['。', '！', '？', '；', '，', ';', '!', '?', ',']))
        .flat_map(|l| l.split(". "))
        .filter(|c| names(c))
        .collect();
    clauses.iter().any(|c| !has(&NOT, c)) && !clauses.iter().any(|c| has(&HANDS_OFF, c))
}

fn refuse(code: ErrorCode, message: impl Into<String>, hint: impl Into<String>) -> CaptainError {
    CaptainError::new(code, message).with_hint(hint)
}

fn ask_them(number: &str, why: &str) -> String {
    format!(
        "{why}. Ask with `capi ask create \"<that, and whether your commits may go to #{number}>\" --options \"Push them to #{number}\" --options \"Open a PR of its own\"` (in the person's language, the number in both the question and the yes), and run this again only after their yes"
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
        if !is_named(&self.store.query(|c| c.persons_words(&task.id))?, &url) {
            return Err(refuse(
                ErrorCode::Forbidden,
                format!("nothing the person said for this task names #{number} as a PR to change"),
                ask_them(
                    number,
                    "What an agent wrote does not count, nor does the PR itself",
                ),
            ));
        }
        let repo_p = Path::new(&rec.repo);
        let pr = self.open_there(repo_p, &url).await?;
        let branch = pr.head_ref_name.as_str();
        if pr.is_cross_repository {
            return Err(refuse(
                ErrorCode::Conflict,
                format!("#{number} comes from a fork, where Quoll does not push"),
                ask_them(number, "Say so, and offer a PR of its own instead"),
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
                ask_them(number, "Say so, and offer a PR of its own instead"),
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
        if !is_named(&self.store.query(|c| c.persons_words(&task.id))?, &url) {
            return Ok(false);
        }
        let pr = match self.open_there(repo_p, &url).await {
            Ok(pr) => pr,
            Err(e) if e.body.code == ErrorCode::NotFound => return Ok(false),
            Err(e) => return Err(e),
        };
        let theirs = &pr.head_ref_name;
        let default = self.worktrees.default_branch(repo_p).await;
        let number = url.rsplit('/').next().unwrap_or_default();
        match self
            .push_there(task, repo_p, theirs, &default, number)
            .await
        {
            Ok(_) => {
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
                    "The task's latest commits are not on {url} yet: {MOVED} {theirs} meanwhile. Nothing is lost: they are on {branch} here. Merge {branch} into {theirs}, or reopen the task and say that it takes the new commits in."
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
        let found = gh_read::ask(&args, &self.gh(repo_p).await).await?;
        let open: Vec<Open> =
            serde_json::from_str(found.as_deref().unwrap_or_default()).unwrap_or_default();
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
            Stand::Moved => return Err(moved()),
        }
        self.upload_lfs(repo_p, &self.worktrees.branch_of(&task.id))
            .await
            .map_err(|why| CaptainError::new(ErrorCode::Conflict, why))?;
        let out = self.worktrees.push_commit(repo_p, &sha, branch).await;
        if out.code == 0 {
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

#[cfg(test)]
mod tests {
    use super::*;

    const URL: &str = "https://github.com/acme/app/pull/6";

    fn named(words: &str) -> bool {
        is_named(&[words.to_owned()], URL)
    }

    #[test]
    fn only_the_persons_words_that_name_it_count() {
        for words in [
            "把 Dana 说的加到 #6 里，不另开 PR",
            "Dana 在 #6 提的要改",
            "不要开新的 PR，直接改 #6",
            "Add her wish to PR 6",
            "Fix https://github.com/acme/app/pull/6 please",
            "Push them to #6",
        ] {
            assert!(named(words), "{words}");
        }
        for words in [
            "",
            "加一段说明",
            "照 #60 那样做",
            "Fix https://github.com/acme/api/pull/6",
            "别动 #6",
            "先不管 #6",
            "Leave #6 alone",
            "> 要把提交推到 #6 吗？\n先放着",
            "参考 #6 的写法。别改 #6",
        ] {
            assert!(!named(words), "{words}");
        }
    }
}
