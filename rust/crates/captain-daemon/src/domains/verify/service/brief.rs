//! What a verifier is told.

use std::path::Path;

pub(super) mod decided;

use super::{Verify, findings, lessons, person, proven, told};
use crate::domains::git::ship::auto_pr;
use crate::domains::git::worktrees::OwnWork;
use crate::domains::runs::service::posts::told_to_a_check;
use crate::domains::sources::pr_checks::last_seen;
use crate::domains::subscriptions::pr_links::prs_in;
use crate::domains::verify::uncommitted::sections;
use crate::domains::workspace_config::PullRequestMode;
use captain_core::domains::plans::MOCKUP_HEADING;
use captain_core::{Core, Task};
use captain_protocol::CaptainError;

/// The one judgement beyond the criteria: a task that did none of what it was for never passes.
const GOAL_RULE: &str = "One check comes before the criteria: did the work do what the task is for, as its title and the goal of its brief say? When the steps that would have done it did not run (the sandbox blocked them, a permission was refused, a tool or service was missing, the worker skipped them), the goal is not reached and the result is never pass, even if a criterion or the brief accepts \"skipped\" or a report of what was blocked: record partial when a real part of the goal was reached, fail when none was, and start the summary with \"Goal not reached:\", naming each step that did not run and why. A criterion that holds only because it accepts such a skip counts as not met in the score. Only the person's own words, quoted in this brief, can drop a step. A task whose goal is to find something out reaches it by reporting what it found, and a step that had nothing to do (a cache already empty) did run. This is about steps that did not run, not about how well the goal was reached: that is what the criteria are for. The goal is the outcome, not the way the brief says to get there: an order, a method or a pace that the result does not show is not a step that did not run.";

/// A verifier could not open a page itself, and called a button missing that a screenshot happened not
/// to show, or a page unproven for want of one (Luke's website, 12/25). It never starts a Chrome of
/// its own: in its sandbox that fails (real Claude, 12/23). In four checks it saved the wide pictures and
/// opened none, and passed a table that had lost a column (real Claude, 12/25).
const PAGES: &str = "- A criterion about how a page looks or behaves: look at the page itself. Start the server as the repository says (in the background, on a free port), then `capi browser check http://localhost:<port>/<path>` shows it on a phone and on a desktop in one call: pictures of the whole page (open them with Read, and see that it is this project's page: the port may belong to another program), errors of the console, pictures that did not load, scrolling sideways. Do not start a Chrome of your own. What a task with subtasks does as a whole you walk through yourself: a subtask's screenshots show only its own part, before the parts were merged. What a page does, you do: `capi browser open <address> --json` gives a tab, and `capi browser do <tab> \"type Email = ann@example.com\" \"click Sign in\" \"see Welcome\"` works it by the names a person reads, several steps in one call (`capi browser snapshot <tab>` lists the names). The pages behind a sign-in or a sent form are the ones nobody has looked at: go there that way, and before you sign out or go on, `capi browser check <tab>` takes that tab at both widths. Open the pictures of both widths with Read, the wide one too, and see that every column and text is whole: a table inside a box of its own can lose a column while `sideways` is 0. `sidewaysInside` names what is cut off or scrolls inside its box, at each width by itself: a carousel may, a column the person needs may not. Quoll holds a pass to it: under Details, say of each `Cut off <what, at which width>: <meant so | fault>, <what the picture shows>`. A page that you did not see at one of the widths you name under Details. `curl` is for what no page shows, never in place of this. A worker's screenshot counts only for a state you cannot reach, and only once you opened it. That a screenshot is missing, or that something does not show in one, is never a [fail]: look yourself. [unchecked] is only for what none of this shows, never [pass] from reading the CSS. Note the pid of a server as you start it (`echo $!`), stop it by that pid, never by its name (another task may run the same command), and close your tabs before you record the verdict.";

/// A website passed a check of its features, wording and width, and was plain (Luke 12/25).
const LOOK: &str = "- A criterion about how a page looks: judge it as the person will see it, not from the CSS. Have the finished page and the mockup's page side by side at both widths: `capi browser check` for the one, `capi browser check <page of the mockup> --mockup <task> --hash <hash>` (both stand in the brief's section on the mockup) for the other. [fail] when the page is visibly plainer than the mockup: a picture that is missing or an empty frame, a label in place of a picture, an unstyled button or field, type, colours or spacing that fell away, something cut off. [fail] too when a page states a fact about the person or their business that neither they nor the brief gave (a name, a price, a review, somebody else's video as theirs) as if it were true; the same in square brackets (\"[your name]\") is right. Say in one sentence which page and what the worker has to change. That its features work says nothing about its look.";

/// A verifier ran whole suites over and over for a small change, one of them on an old copy, and
/// stopped containers that other tests may have used to clean up after itself (Luke 12/24). Another
/// measured the old slow code again, 18 minutes for a change of a few lines (real Claude, 12/24).
const RUNNING: &str = "- Every file you make (a pid, a log, a copy of the work, a database) goes under `$TMPDIR`, which only this check has: another check runs beside yours and writes to the same names in /tmp.\n- Check with the narrowest commands that show it, and run each once: in the foreground, a long one with the longest `timeout` your Bash tool takes, all in one call: `out=$(mktemp); <command> > \"$out\" 2>&1; echo \"exit $?\"; echo \"$out\"; tail -n 40 \"$out\"`. The file is there to read again as often as you like. Quoll keeps a record of tests it saw end that way, so that no later check has to run them again; in the background, or with nothing on the screen, it sees nothing. Only what takes longer than that `timeout` goes to the background. How slow or broken something was before this change is no question of yours when the worker's evidence has the command and its number: take that, never measure the old code again, and measure the new code once. Where you must measure something slow, take an amount of data that keeps one run under a minute. Other agents and the person work on this computer at the same time: never stop, remove or prune a container, process or server that you did not start yourself in this check, not even to clean up. Before you run a suite that uses containers, read what its script does: where it would do that to containers that are up now, do not run it.";

/// The person follows a check on the task's page (Luke 12/24: "verifier session is not visible?").
/// In the command's own field, not as text: a reply without a command ends the turn.
const SAY_WHICH: &str = "- The person follows your check live. Start the `description` of each Bash call with the number of the criterion it is for, in square brackets: `[2] Run the unit tests`. Leave the number out when it is for no single criterion. Write the description in the language of your verdict's summary.";

/// Verifiers wrote `timeout 590 …` by habit.
const NO_TIMEOUT: &str = "- This is macOS: there is no `timeout` command, and `sed`, `date` and `stat` take BSD options.";

fn running() -> String {
    if cfg!(target_os = "macos") {
        format!("{RUNNING}\n{SAY_WHICH}\n{NO_TIMEOUT}")
    } else {
        format!("{RUNNING}\n{SAY_WHICH}")
    }
}

/// The person allowed a worker a command, twice; the verifier's sandbox stopped the same command and
/// the criterion came back as a third card (real Claude, 12/24, round 8).
const ALLOWED: &str = "- The person allowed the worker to run the commands below (one marked OUTSIDE SANDBOX, outside it), so the worker running them is approved, not a way around a limit. That does not hold for you: run again only what is one of the repository's own checks, as your instructions say, and nothing that changes or deletes something. Judge a criterion that needs it from the output the worker recorded and from the code: [pass] when they show it, with \"not run again here\" on its line, [fail] when they say otherwise. It is [unchecked] only when the worker recorded no output of it.";

/// `brief`: the task as its worker got it.
fn of_pages(brief: &str) -> String {
    if brief.contains(MOCKUP_HEADING) {
        format!("{PAGES}\n{LOOK}")
    } else {
        PAGES.to_owned()
    }
}

fn gets_pr(c: &Core, task: &Task) -> Result<bool, CaptainError> {
    Ok(task.parent_id.is_none() || c.is_pr_unit(task)?)
}

/// Those of `prs` that were neither merged nor closed: one that was does not hold this work.
fn still_open(c: &Core, prs: &[String]) -> Result<Vec<String>, CaptainError> {
    let mut open = Vec::new();
    for url in prs {
        let key = prs_in(url).into_iter().next().map(|(key, _)| key);
        let seen = match key {
            Some(key) => last_seen(c, &key)?,
            None => None,
        };
        if seen.is_none_or(|s| s.state == "OPEN") {
            open.push(url.clone());
        }
    }
    Ok(open)
}

/// A verifier cannot look at GitHub: `gh` fails in its sandbox with a TLS error, and one reported a
/// criterion about the PR as unmet for that alone (Luke 12/22). `opens_later`: Captain opens this
/// task's PR once it passes. That holds for a part with a PR of its own, and for new work on a task
/// whose PR is merged: no check could see that PR, and its card had no other way out than to accept
/// it as it was (real Claude, 12/25).
fn pull_request(prs: &[String], opens_later: bool) -> String {
    const NO_GH: &str = "`gh` may not work for you (a TLS or network error says nothing about the PR); `capi source pr <url>` has its state once Quoll has polled it, and no data there is not the work's failure. Leave both out of the summary: not being able to look says nothing the person needs.";
    if !prs.is_empty() {
        return format!(
            "- Quoll opened this pull request from the task's branch, so it exists: {}. {NO_GH}",
            prs.join(", ")
        );
    }
    if opens_later {
        return format!(
            "- Quoll has opened no pull request for this work yet. When the repository is on GitHub (`git remote -v`) it opens a draft one by itself right after you pass the task, which nobody can see before that: a criterion that a PR is open for this work is [pass], with \"opens after this check\" on its line. {NO_GH}"
        );
    }
    String::new()
}

/// Only Captain can push the branch, and it does so after the pass. A check failed finished work
/// because GitHub had been out of reach for Captain, and nobody in the tree could mend that (Luke
/// 12/24).
const CAPTAIN_PUSHES: &str = "- Pushing this branch is Quoll's job, not the worker's: it does that after the check (a subtask goes out with its tree) and tries again by itself when the network was away. So a criterion that this work is pushed, on origin or in its pull request holds when it is committed on this branch. A push of this branch that is missing or failed, also when the task's log or a card says so, never lowers the result and is no step that did not run; leave it out of the summary.";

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
        commands: Option<&[String]>,
    ) -> Result<String, CaptainError> {
        let words = self.store.query(|c| told_to_a_check(c, &task.id))?;
        let brief = [
            self.brief(task, own, commands)?,
            self.whole(task)?,
            self.carefully(task)?,
            words,
        ];
        let brief = brief.into_iter().filter(|s| !s.is_empty());
        let brief = brief.collect::<Vec<_>>().join("\n\n");
        let Some(own) = own else {
            return Ok(brief);
        };
        let found = sections(&self.worktrees, &task.id, path, &own.base).await;
        let seen = match commands {
            Some(_) => {
                let seen = self.proven.on(Path::new(path)).await;
                if !seen.is_empty() {
                    // The person and Captain ask what stands behind a worker's word, too.
                    self.note(&task.id, &proven::noted(&seen))?;
                }
                proven::section(&seen)
            }
            // The task changed no file, so it needs no checks of the repository's.
            None => String::new(),
        };
        let given = lessons::section(&self.given(task)?);
        let before = self.only_merged(task, own, path).await?;
        Ok([brief, before, found, seen, given, Self::deeper(task)]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join("\n\n"))
    }

    /// The notes, the brief as the worker got it, and what a plan the person approved decided.
    fn stored(&self, id: &str) -> Result<(person::Notes, String, String), CaptainError> {
        self.store.query(|c| {
            let mut notes = person::notes(c, id)?;
            notes.prs = still_open(c, &notes.prs)?;
            Ok((
                notes,
                c.task_brief(id)?.brief,
                decided::section(&c.plan_decided(id)?),
            ))
        })
    }

    /// `commands`: the person's checks that passed, or `None` where the task changed no file they
    /// could be about.
    pub(super) fn brief(
        &self,
        task: &Task,
        own: Option<&OwnWork>,
        commands: Option<&[String]>,
    ) -> Result<String, CaptainError> {
        let (
            person::Notes {
                evidence,
                below,
                person,
                refused,
                allowed,
                prs,
            },
            task_brief,
            decided,
        ) = self.stored(&task.id)?;
        let base_sha = own.map(|o| o.base.as_str());
        let delivers = base_sha.is_some() && auto_pr(&self.rt.config) != PullRequestMode::Off;
        let check = [
            "## How to check".to_owned(),
            base_sha.map_or_else(
                || "- What it produced: the files the evidence names; `ls -la` and read them.".to_owned(),
                |b| format!("- What changed: `git status`, `git log --oneline {b}..HEAD`, `git diff {b}` (includes uncommitted work)."),
            ),
            own.map_or_else(String::new, landed_before),
            if base_sha.is_none() {
                "- There is no repository, so no build or test commands.".to_owned()
            } else if let Some([]) = commands {
                // Dogfood #305: nobody ran the repository's own linters and the PR would fail them.
                "- No verify commands are configured for this repository. If the worker's evidence names none of the repository's own checks (the linters, formatters and tests its config sets), run the ones that only read (e.g. a linter without --fix) and say in the summary what they report.".to_owned()
            } else if let Some(commands) = commands {
                format!(
                    "- These already passed here: {}.",
                    commands.iter().map(|c| format!("`{c}`")).collect::<Vec<_>>().join(", ")
                )
            } else {
                super::light::NO_FILE_CHANGED.to_owned()
            },
            if evidence.is_empty() && !below.is_empty() {
                String::new()
            } else if evidence.is_empty() {
                "- The worker logged no evidence.".to_owned()
            } else {
                format!("- The worker's evidence:\n{}", evidence.join("\n"))
            },
            if below.is_empty() {
                String::new()
            } else {
                format!("- What the workers of its subtasks logged as evidence, for their part and at that time:\n{}", below.join("\n"))
            },
            running(),
            of_pages(&task_brief),
            if refused.is_empty() {
                String::new()
            } else {
                format!("- The person refused these commands, so they never ran:\n{}", refused.join("\n"))
            },
            if allowed.is_empty() {
                String::new()
            } else {
                format!("{ALLOWED}\n{}", allowed.join("\n"))
            },
            pull_request(&prs, delivers && self.store.query(|c| gets_pr(c, task))?),
            if delivers { CAPTAIN_PUSHES.to_owned() } else { String::new() },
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
            findings::WHAT_COUNTS,
            count.as_deref().unwrap_or_default(),
            "`capi verdict record --result <pass|partial|fail> --passed <criteria met> --total <criteria> --summary '<summary>'`",
            findings::SHAPE,
            findings::UNCHECKED,
            older.as_deref().unwrap_or_default(),
            "pass = every criterion holds; partial = some do; fail = none do, or the work is missing.",
            // Luke 12/21: "free disk space" passed with nothing freed. The sandbox had stopped every
            // command, and the criteria accepted "skipped, with the reason".
            GOAL_RULE,
            &decided,
            // Mac mini 12/17: each round a verifier found a new formatting nit, the leader added a
            // draft to fix it, and the root never passed.
            "Judge only what the criteria and the person's quoted requests say. Style, formatting or wording a criterion does not ask for never lowers the result; mention it under Details as a note if it matters.",
            "You may run the code to check it; do not change, create or commit any file in this directory: Quoll compares it before and after, and a verifier that changed it has its verdict thrown away. A few dangerous commands (force pushes, merges, sudo…) are refused. If a command is refused or fails, judge from what you can read, and say so in the summary. A check that cannot run here (no network to install a tool, a tool that is missing) is not the work's failure: never estimate its result by hand (counting line widths for a linter, say); say in the summary that it was not run here and judge that criterion from the rest of what you read, the worker's evidence included. Always record a verdict before you stop, even an uncertain one.",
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
                "Another agent did this task in this directory (its git worktree, on the task's own branch). Judge whether the work meets every acceptance criterion. Do not change any file. Quoll merges this branch (into its parent task's branch, or the default branch for a top-level task) only after you pass it, so the work is not there yet: a criterion that the work is committed, or lands on the default branch, holds when it is committed on this branch. The default branch, or work this task builds on, may have been merged into it since the task was written, to keep its PR free of conflicts. That is not this task's change: where a criterion compares with a commit or an earlier state, judge what this task itself changed, and what such a merge brought in fails nothing.".to_owned()
            },
            format!("## The task as the worker got it\n\n{task_brief}"),
            // Dogfood #302: the person told the worker in its terminal to drop an example; the
            // verifier never saw it and returned partial for the missing example.
            told::section(&person),
            check,
            report,
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join("\n\n"))
    }
}

#[cfg(test)]
#[path = "brief_tests.rs"]
mod tests;
