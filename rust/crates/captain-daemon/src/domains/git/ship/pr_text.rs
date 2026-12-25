//! The title and text of a PR nobody wrote one for: what its commits say. The task's title and brief
//! are orders to a worker, in the person's language. As a PR they told a reviewer what to do instead
//! of what changed, and a squash merge put the task's title on a main full of `fix: …` commits
//! (real use, 12/23).

use std::path::Path;

use captain_core::{Task, TaskIntent, TaskTreeParams};
use captain_protocol::CaptainError;

use super::ShipTrees;
use super::pr_checked;
use super::units::Base;
use crate::domains::git::cmd::git;
use crate::domains::git::worktrees::{HEADS, has_han};
use crate::domains::plans::top_of;
use crate::domains::subscriptions::pr_links::task_of_branch;
use crate::run_control::short_id;

/// Past this many the list says how many more there are.
const MAX_LISTED: usize = 30;
/// Up to so many commits are listed with their whole messages; of more, only the first is.
const MAX_TOLD: usize = 5;
const LATER: &str = "Later commits, oldest first. Where one says something else than the text above it, the later one holds:\n";
/// A longer line of a brief is no title.
const MAX_TITLE: usize = 100;

#[derive(Debug, PartialEq, Eq)]
pub(super) struct PrText {
    pub title: String,
    pub body: String,
    /// What the check found, on its own, for a PR whose text is its worker's; empty without one.
    pub checked: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Commit {
    pub subject: String,
    pub body: String,
}

/// Lines git or an agent adds at the end of a message: about who wrote it, not about the change.
fn is_trailer(line: &str) -> bool {
    let line = line.trim();
    line.is_empty()
        || line.split_once(": ").is_some_and(|(key, _)| {
            key.ends_with("-by") || key.ends_with("-By") || key == "Claude-Session"
        })
        || line.contains("Generated with [Claude Code]")
}

/// `git log` in the format of [`ShipTrees::commits`], oldest first.
pub(super) fn parse(log: &str) -> Vec<Commit> {
    log.split('\u{1e}')
        .filter_map(|c| c.trim().split_once('\u{1f}'))
        .map(|(subject, body)| {
            let mut lines: Vec<&str> = body.trim().lines().collect();
            while lines.last().is_some_and(|l| is_trailer(l)) {
                lines.pop();
            }
            Commit {
                subject: subject.trim().to_owned(),
                body: lines.join("\n"),
            }
        })
        .filter(|c| !c.subject.is_empty())
        .collect()
}

/// One commit in a list, with the rest of its message below it when `told`.
fn listed(c: &Commit, told: bool) -> String {
    let mut out = format!("- {}", c.subject);
    if told && !c.body.is_empty() {
        out.push('\n');
        for line in c.body.lines() {
            out.push('\n');
            if !line.trim().is_empty() {
                out.push_str("  ");
                out.push_str(line);
            }
        }
        out.push('\n');
    }
    out
}

/// What the commits change, or `None` without any. A PR sent back for one correction had its full
/// description cut down to two subjects (real Claude, 12/24).
pub(super) fn changes(commits: &[Commit]) -> Option<String> {
    match commits {
        [] => None,
        // Its subject is the PR's title already.
        [one] if one.body.is_empty() => Some(format!("- {}", one.subject)),
        [one] => Some(one.body.clone()),
        many => {
            let mut lines: Vec<String> = many
                .iter()
                .take(MAX_LISTED)
                .enumerate()
                .map(|(i, c)| listed(c, i == 0 || many.len() <= MAX_TOLD))
                .collect();
            // "The exit code stays 2" stood above the commit that made it 1 (real Claude, 12/25).
            if many.first().is_some_and(|c| !c.body.is_empty()) {
                lines.insert(1, LATER.to_owned());
            }
            if let Some(last) = lines.last_mut() {
                last.truncate(last.trim_end().len());
            }
            if many.len() > MAX_LISTED {
                lines.push(format!("- … and {} more commits", many.len() - MAX_LISTED));
            }
            Some(lines.join("\n"))
        }
    }
}

/// One task's commits open with the change itself, and what follows corrects it. The first commit
/// of a tree is only its first subtask's, so a tree goes by its own title, unless that is Chinese
/// and the repository is not: two such titles ended up on an English main (real use, 12/23). Then
/// it is the title its leader put into its brief, else the commit that says most.
pub(super) fn title(task: &Task, commits: &[Commit], shared: bool) -> String {
    match commits {
        [first, rest @ ..] if rest.is_empty() || !shared => first.subject.clone(),
        [first, rest @ ..]
            if has_han(&task.title) && !commits.iter().any(|c| has_han(&c.subject)) =>
        {
            named(&task.brief).unwrap_or_else(|| {
                format!("{} (and {} more)", telling(first, rest).subject, rest.len())
            })
        }
        _ => task.title.clone(),
    }
}

/// A verdict without its account of Quoll's lessons ("Lesson 1, …: does not apply") and of the
/// plan's decisions ("Decision 1: kept"), which says nothing to who reads the PR (real Claude, 12/24).
pub(super) fn for_reviewers(summary: &str) -> String {
    const DETAILS: &str = "Details:";
    let account = |s: &str| {
        let s = s.trim_start_matches([' ', '-', '*']);
        s.strip_prefix("Lesson ")
            .or_else(|| s.strip_prefix("Decision "))
            .is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
    };
    let mut lines: Vec<&str> = Vec::new();
    for l in summary.lines() {
        if account(l) {
            // The heading of such a list goes with it: "决定核对：" stood alone (real Claude, 12/25).
            let heads = |l: &&str| {
                let l = l.trim();
                l != DETAILS && (l.ends_with(COLONS) || l.starts_with('#'))
            };
            if lines.last().is_some_and(heads) {
                lines.pop();
            }
            continue;
        }
        lines.push(match l.strip_prefix(DETAILS) {
            Some(rest) if account(rest) => DETAILS,
            _ => written_on(l, &account),
        });
    }
    while lines
        .last()
        .is_some_and(|l| l.trim().is_empty() || l.trim() == DETAILS)
    {
        lines.pop();
    }
    lines.join("\n")
}

const COLONS: [char; 2] = [':', '：'];

/// The line up to where such an account begins behind other sentences, without the words that lead
/// to it ("Decisions: Decision 1: kept"; real Claude, 12/25).
fn written_on<'a>(line: &'a str, account: &impl Fn(&str) -> bool) -> &'a str {
    let ends = ['.', '。', ';', '；'];
    line.char_indices()
        .filter(|(_, c)| matches!(c, 'L' | 'D'))
        .map(|(at, _)| line.split_at(at))
        .map(|(before, rest)| (before.trim_end(), rest))
        .filter(|(_, rest)| account(rest))
        .find_map(|(before, _)| {
            if before.ends_with(COLONS) {
                let end = before.rfind(ends);
                return Some(end.map_or("", |at| {
                    let len = before[at..].chars().next().map_or(0, char::len_utf8);
                    &before[..at + len]
                }));
            }
            before.ends_with(ends).then_some(before)
        })
        .unwrap_or(line)
}

/// The line `PR title: …` of a brief, which the leader's guide asks for. A part that brought member
/// login was called "Keep the bookings in an SQLite database (and 4 more)" (real Claude, 12/24).
fn named(brief: &str) -> Option<String> {
    let line = brief.lines().rev().find_map(|l| {
        let l = l.trim().trim_start_matches("- ").trim_matches('`');
        l.strip_prefix("PR title:")
    })?;
    let title = line.trim().trim_matches('`').trim();
    let fits = !title.is_empty() && title.chars().count() <= MAX_TITLE && !has_han(title);
    fits.then(|| title.to_owned())
}

/// The first feature, else the first fix, else the first commit. The PR with the ordering of a
/// restaurant was called "docs: two looks for the kitchen screen …" (real Claude, 12/23).
fn telling<'a>(first: &'a Commit, rest: &'a [Commit]) -> &'a Commit {
    let of = |kind: &str| {
        std::iter::once(first).chain(rest).find(|c| {
            c.subject
                .strip_prefix(kind)
                .is_some_and(|r| r.starts_with([':', '(', '!']))
        })
    };
    of("feat").or_else(|| of("fix")).unwrap_or(first)
}

fn joined(parts: &[String]) -> String {
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let said = parts.into_iter().filter(|s| !s.trim().is_empty());
    said.collect::<Vec<_>>().join("\n\n")
}

impl ShipTrees {
    /// The commits the PR would show, oldest first; none when git cannot say. Not those of an
    /// earlier PR of the branch that was merged: a squash leaves them out of the base, and the
    /// second PR of a task then had the title and text of the first (real use, 12/23). Nor those
    /// of the subtasks a subtask builds on, which stay in its branch after they were squashed:
    /// each PR of the tree had the first one's title.
    pub(super) async fn commits(
        &self,
        task: &Task,
        repo_p: &Path,
        branch: &str,
        base: &str,
    ) -> Result<Vec<Commit>, CaptainError> {
        let mut below = Vec::new();
        if self.worktrees.is_pr_unit(task)? {
            let on = self.worktrees.stacked_on(repo_p, task).await?;
            below.extend(
                on.iter()
                    .map(|t| format!("refs/heads/{}", self.worktrees.branch_of(&t.id))),
            );
        }
        let mut out = vec![self.worktrees.remote_ref(repo_p, base).await];
        // A stacked PR goes into another task's branch, which lacks what main has got since. With main
        // merged in, it had the title of whatever was merged there last (real Claude, 12/25).
        let default = self.worktrees.default_branch(repo_p).await;
        out.push(self.worktrees.remote_ref(repo_p, &default).await);
        out.push(self.worktrees.default_ref(repo_p).await);
        let mut found = Vec::new();
        if let Some(last) = self.merged_pr(repo_p, branch).await? {
            // Reverted since, and in this branch again: the new PR brings all of it.
            if let Some(range) = self.back_again(repo_p, branch, base, &last).await {
                found = self.log(repo_p, &range, &below).await;
            }
            if !self.missed_main(repo_p, &last).await? {
                out.push(last.head_ref_oid);
            }
        }
        out.extend(below);
        let range = [
            format!("refs/heads/{branch}"),
            format!("^{}", self.worktrees.branch_ref(repo_p, base).await),
        ];
        // Started from the unfinished work of another tree, it had that one's title (real Claude,
        // 12/23, 3 of 3).
        let others = self.earlier_trees(task, repo_p).await?;
        let mut own = Vec::new();
        if !others.is_empty() {
            let range: Vec<String> = range.iter().cloned().chain(others).collect();
            own = self.log(repo_p, &range, &out).await;
        }
        if own.is_empty() {
            own = self.log(repo_p, &range, &out).await;
        }
        found.extend(own);
        Ok(found)
    }

    /// `^<branch>` for the work of trees that are older than that of `task` and not on the default
    /// branch, and of older parts of its own tree when each has a PR of its own: one that started
    /// from their work, though nobody said that it waits for them, had the title of the first
    /// (real Claude, 12/24). A younger one may have started from this one's work, which stays this
    /// one's.
    async fn earlier_trees(&self, task: &Task, repo_p: &Path) -> Result<Vec<String>, CaptainError> {
        let default = self.worktrees.default_ref(repo_p).await;
        let opts = self.worktrees.git_options(repo_p);
        let args = [
            "for-each-ref",
            "--format=%(refname)",
            "--no-merged",
            &default,
            HEADS[0],
            HEADS[1],
        ];
        let open = Box::pin(git(repo_p, &args, &opts)).await;
        if open.code != 0 {
            return Ok(Vec::new());
        }
        let part = self.worktrees.is_pr_unit(task)? && task.parent_id.is_some();
        self.store.query(|c| {
            let nodes = c.task_nodes()?;
            let top = |id: &str| {
                let id = top_of(&nodes, nodes.get(id)?)?;
                nodes.get(&id).map(|n| &n.task)
            };
            let Some(mine) = top(&task.id) else {
                return Ok(Vec::new());
            };
            let older = |full: &&str| {
                let of = full
                    .strip_prefix("refs/heads/")
                    .and_then(|b| task_of_branch(c, b).ok().flatten());
                let Some((t, id)) = of.and_then(|id| Some((top(&id)?, id))) else {
                    return false;
                };
                if t.id != mine.id {
                    return (&t.created_at, &t.id) < (&mine.created_at, &mine.id);
                }
                part && nodes.get(&id).is_some_and(|n| {
                    n.task.parent_id == task.parent_id
                        && (&n.task.created_at, &n.task.id) < (&task.created_at, &task.id)
                })
            };
            let open = open.stdout.lines().filter(older);
            Ok(open.map(|full| format!("^{full}")).collect())
        })
    }

    /// The commits of `range` that none of `known` has; one of those may not exist.
    async fn log(&self, repo_p: &Path, range: &[String], known: &[String]) -> Vec<Commit> {
        let opts = self.worktrees.git_options(repo_p);
        let mut args: Vec<String> = ["log", "--reverse", "--no-merges", "--format=%s%x1f%b%x1e"]
            .map(str::to_owned)
            .into();
        args.extend_from_slice(range);
        for r in known {
            let there = format!("{r}^{{commit}}");
            let there = ["cat-file", "-e", &there];
            if Box::pin(git(repo_p, &there, &opts)).await.code == 0 {
                args.push(format!("^{r}"));
            }
        }
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        let log = Box::pin(git(repo_p, &args, &opts)).await;
        if log.code == 0 {
            parse(&log.stdout)
        } else {
            Vec::new()
        }
    }

    /// [`Self::pr_text`] of the task's branch with what a reviewer must know before it.
    pub(super) async fn whole_text(
        &self,
        task: &Task,
        repo_p: &Path,
        base: &Base,
    ) -> Result<PrText, CaptainError> {
        let branch = self.worktrees.branch_of(&task.id);
        let text = self.pr_text(task, repo_p, &branch, base).await?;
        let theirs = Box::pin(self.borrowed_in_pr(task, repo_p, &branch, &base.branch)).await?;
        let hook = self.skipped_hook(repo_p).await;
        Ok(PrText {
            body: format!("{}{theirs}{}{}", base.note(), text.body, hook.in_pr()),
            title: text.title,
            checked: text.checked,
        })
    }

    /// A task still being worked on may carry an old failed verdict, which says nothing about what
    /// the PR holds now.
    pub(super) async fn pr_text(
        &self,
        task: &Task,
        repo_p: &Path,
        branch: &str,
        base: &Base,
    ) -> Result<PrText, CaptainError> {
        let commits = self.commits(task, repo_p, branch, &base.branch).await?;
        let done = task.intent == TaskIntent::Done;
        let passed = done && self.passed(&task.id)?;
        let verdict = self
            .store
            .query(|c| c.verdict_list(&task.id))?
            .into_iter()
            .next()
            .filter(|_| passed);
        let tree = self.store.query(|c| {
            c.task_tree(&TaskTreeParams {
                root_id: Some(task.id.clone()),
                ..TaskTreeParams::default()
            })
        })?;
        let kids: Vec<String> = tree
            .nodes
            .iter()
            .filter(|n| n.task.id != task.id && n.task.intent != TaskIntent::Cancelled)
            .map(|n| format!("- {}", n.task.title))
            .collect();
        let shared = !kids.is_empty();
        // Whoever pushes to the PR later, this stays true.
        let at = match self.worktrees.checked_commit(repo_p, &task.id).await {
            Some(sha) => format!("\n\nChecked at {sha}. Commits after it are not covered."),
            None => String::new(),
        };
        let verification = verdict.map_or_else(String::new, |v| {
            format!("## Verification\n\n{}{at}", for_reviewers(&v.summary))
        });
        let acceptance = if task.acceptance.is_empty() {
            String::new()
        } else {
            format!(
                "<details><summary>Acceptance criteria</summary>\n\n{}\n\n</details>",
                task.acceptance
            )
        };
        let checked = if passed {
            joined(&[verification, acceptance.clone()])
        } else {
            String::new()
        };
        let parts = [
            changes(&commits)
                .map_or_else(|| task.brief.clone(), |c| format!("## What changed\n\n{c}")),
            if kids.is_empty() {
                String::new()
            } else {
                format!("## Tasks\n\n{}", kids.join("\n"))
            },
            if passed {
                pr_checked::part(&checked)
            } else {
                acceptance
            },
            format!(
                "_Opened by Quoll for task {} {}._",
                short_id(&task.id),
                if passed {
                    "after its tree passed verification"
                } else if done {
                    "after it was marked done; it did not pass a verification"
                } else {
                    "before its verification"
                }
            ),
        ];
        Ok(PrText {
            title: title(task, &commits, shared),
            body: joined(&parts),
            checked,
        })
    }
}
