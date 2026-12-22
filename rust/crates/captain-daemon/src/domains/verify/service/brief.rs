//! What a verifier is told.

use super::{Verify, findings, person};
use crate::domains::git::ship::auto_pr;
use crate::domains::git::worktrees::OwnWork;
use crate::domains::verify::uncommitted::sections;
use crate::domains::workspace_config::PullRequestMode;
use captain_core::Task;
use captain_protocol::CaptainError;

/// The one judgement beyond the criteria: a task that did none of what it was for never passes.
const GOAL_RULE: &str = "One check comes before the criteria: did the work do what the task is for, as its title and the goal of its brief say? When the steps that would have done it did not run (the sandbox blocked them, a permission was refused, a tool or service was missing, the worker skipped them), the goal is not reached and the result is never pass, even if a criterion or the brief accepts \"skipped\" or a report of what was blocked: record partial when a real part of the goal was reached, fail when none was, and start the summary with \"Goal not reached:\", naming each step that did not run and why. A criterion that holds only because it accepts such a skip counts as not met in the score. Only the person's own words, quoted in this brief, can drop a step. A task whose goal is to find something out reaches it by reporting what it found, and a step that had nothing to do (a cache already empty) did run. This is about steps that did not run, not about how well the goal was reached: that is what the criteria are for. The goal is the outcome, not the way the brief says to get there: an order, a method or a pace that the result does not show is not a step that did not run.";

/// A verifier cannot look at GitHub: `gh` fails in its sandbox with a TLS error, and one reported a
/// criterion about the PR as unmet for that alone (Luke 12/22). `opens_later`: Captain opens this
/// task's PR once it passes.
fn pull_request(prs: &[String], opens_later: bool) -> String {
    const NO_GH: &str = "`gh` does not work in your sandbox (a TLS or network error says nothing about the PR); `capi source pr <url>` has its state once Captain has polled it, and no data there is not the work's failure. Leave both out of the summary: not being able to look says nothing the person needs.";
    if !prs.is_empty() {
        return format!(
            "- Captain opened this pull request from the task's branch, so it exists: {}. {NO_GH}",
            prs.join(", ")
        );
    }
    if opens_later {
        return format!(
            "- Captain has opened no pull request from this branch yet. When the repository is on GitHub (`git remote -v`) it opens a draft one by itself right after you pass the task, so a criterion that a PR is open does not fail for that. {NO_GH}"
        );
    }
    String::new()
}

/// A reopened task whose branch got other tasks' work since: the diff above shows the rest.
fn landed_before(own: &OwnWork) -> String {
    if own.landed.is_empty() {
        return String::new();
    }
    let diffs: Vec<String> = own
        .landed
        .iter()
        .map(|(from, to)| format!("`git diff {from} {to}`"))
        .collect();
    format!(
        "- That is only what is new since this work was last merged. What it had changed before, also part of the task: {}. Everything else on this branch came from other tasks, merged in since: do not judge this work by it.",
        diffs.join(", ")
    )
}

impl Verify {
    /// The brief, with what Captain found in the worktree itself.
    pub(super) async fn brief_at(
        &self,
        task: &Task,
        own: Option<&OwnWork>,
        path: &str,
        commands: &[String],
    ) -> Result<String, CaptainError> {
        let brief = self.brief(task, own, commands)?;
        let Some(own) = own else {
            return Ok(brief);
        };
        let found = sections(&self.worktrees, &task.id, path, &own.base).await;
        Ok(if found.is_empty() {
            brief
        } else {
            format!("{brief}\n\n{found}")
        })
    }

    pub(super) fn brief(
        &self,
        task: &Task,
        own: Option<&OwnWork>,
        commands: &[String],
    ) -> Result<String, CaptainError> {
        let (
            person::Notes {
                evidence,
                person,
                refused,
                allowed,
                prs,
            },
            task_brief,
        ) = self
            .store
            .query(|c| Ok((person::notes(c, &task.id)?, c.task_brief(&task.id)?.brief)))?;
        let base_sha = own.map(|o| o.base.as_str());
        let check = [
            "## How to check".to_owned(),
            base_sha.map_or_else(
                || "- What it produced: the files the evidence names; `ls -la` and read them.".to_owned(),
                |b| format!("- What changed: `git status`, `git log --oneline {b}..HEAD`, `git diff {b}` (includes uncommitted work)."),
            ),
            own.map_or_else(String::new, landed_before),
            if base_sha.is_none() {
                "- There is no repository, so no build or test commands.".to_owned()
            } else if commands.is_empty() {
                // Dogfood #305: nobody ran the repository's own linters and the PR would fail them.
                "- No verify commands are configured for this repository. If the worker's evidence names none of the repository's own checks (the linters, formatters and tests its config sets), run the ones that only read (e.g. a linter without --fix) and say in the summary what they report.".to_owned()
            } else {
                format!(
                    "- These already passed here: {}.",
                    commands.iter().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", ")
                )
            },
            if evidence.is_empty() {
                "- The worker logged no evidence.".to_owned()
            } else {
                format!("- The worker's evidence:\n{}", evidence.join("\n"))
            },
            if refused.is_empty() {
                String::new()
            } else {
                format!("- The person refused these commands, so they never ran:\n{}", refused.join("\n"))
            },
            if allowed.is_empty() {
                String::new()
            } else {
                format!("- The person allowed these commands to run outside the sandbox, so running them there is approved, not a way around it:\n{}", allowed.join("\n"))
            },
            pull_request(&prs, base_sha.is_some() && task.parent_id.is_none() && auto_pr(&self.rt.config) != PullRequestMode::Off),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
        let older = base_sha.map(findings::older_failures);
        let count = findings::count(&task.acceptance, !person.is_empty());
        let report = [
            "## Report",
            // Mac mini 12/17: a verifier judged a sentence of the brief ("exactly once") as a
            // criterion and returned partial four times. 12/22 (Y16): another one ("write one file,
            // then the next") came back as [unchecked] in 4 of 7 tasks, each a card for the person.
            "Count the acceptance criteria: only the items the task lists as its acceptance criteria (under \"Done when\"), plus what the person asked for in their own words where this brief quotes them. The rest of the brief is context: it tells you what the criteria and the goal mean. An instruction in it (do one part before the next, use this tool, keep it short) is not a criterion: it gets no line, no place in the count, no [fail] and no [unchecked], and not being able to tell whether the worker followed it is no reason for partial. When you see that the worker went against one, note it under Details. For each criterion, decide from what you read whether it holds, then run the command below exactly once.",
            count.as_deref().unwrap_or_default(),
            "`capi verdict record --result <pass|partial|fail> --passed <criteria met> --total <criteria> --summary '<summary>'`",
            findings::SHAPE,
            findings::UNCHECKED,
            older.as_deref().unwrap_or_default(),
            "pass = every criterion holds; partial = some do; fail = none do, or the work is missing.",
            // Luke 12/21: "free disk space" passed with nothing freed. The sandbox had stopped every
            // command, and the criteria accepted "skipped, with the reason".
            GOAL_RULE,
            // Mac mini 12/17: each round a verifier found a new formatting nit, the leader added a
            // draft to fix it, and the root never passed.
            "Judge only what the criteria and the person's quoted requests say. Style, formatting or wording a criterion does not ask for never lowers the result; mention it under Details as a note if it matters.",
            "You may run the code to check it (it runs in a sandbox); do not change, create or commit any file in this directory: Captain compares it before and after, and a verifier that changed it has its verdict thrown away. A few dangerous commands (force pushes, merges, sudo…) are refused. If a command is refused or fails, judge from what you can read, and say so in the summary. A check this sandbox cannot run (no network to install a tool, a tool that is missing) is not the work's failure: never estimate its result by hand (counting line widths for a linter, say); say in the summary that it was not run here and judge that criterion from the rest of what you read, the worker's evidence included. Always record a verdict before you stop, even an uncertain one.",
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
        Ok([
            format!("# Verify: {}", task.title),
            if base_sha.is_none() {
                "Another agent did this task in this directory: a plain folder (no git) that the task tree shares, so earlier tasks’ files may be here too. Judge whether the work meets every acceptance criterion. Do not change any file.".to_owned()
            } else {
                "Another agent did this task in this directory (its git worktree, on the task's own branch). Judge whether the work meets every acceptance criterion. Do not change any file. Captain merges this branch (into its parent task's branch, or the default branch for a top-level task) only after you pass it, so the work is not there yet: a criterion that the work is committed, or lands on the default branch, holds when it is committed on this branch.".to_owned()
            },
            format!("## The task as the worker got it\n\n{task_brief}"),
            // Dogfood #302: the person told the worker in its terminal to drop an example; the
            // verifier never saw it and returned partial for the missing example.
            if person.is_empty() {
                String::new()
            } else {
                format!(
                    "## What the person told the agents directly\n\nThe person typed this into an agent's terminal, sent it a message (themselves or through Captain), or answered an agent's question, about the task or one of its subtasks. Where it narrows or changes the brief or a criterion, judge against the person's words. Each thing they ask the result to have or do counts as one more acceptance criterion, also when the list below the task does not name it: a request made after the task was first done is what this round is about. A later request replaces an earlier one it contradicts. Questions, answers to a \"may I\", and remarks on how to work are not criteria.\n{}",
                    person.join("\n")
                )
            },
            check,
            report,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n"))
    }
}
