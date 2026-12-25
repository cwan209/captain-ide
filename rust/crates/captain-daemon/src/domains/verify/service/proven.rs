//! What the daemon itself saw of the checks (tests, linters, builds) run on a task's files. A worker
//! that says its tests passed proves nothing, and a verifier that does not know whether to believe
//! it runs everything again (Luke 12/24). The hooks around a command show how it ended; it counts
//! for as long as no file changes.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use captain_adapters::CheckEnd;
use captain_core::RunRole;
use serde::{Deserialize, Serialize};
use tokio::task::JoinHandle;

use super::super::in_flight::InFlightFile;
use super::super::shell::CommandResult;
use crate::bus::{Bus, Subscription};
use crate::domains::git::worktrees::{FilesNow, Worktrees};
use crate::domains::text::clip;
use crate::run_control::CheckSeen;
use crate::runtime::Runtime;

/// Kept per task, and tasks kept: what is older was about files long changed.
const PER_TASK: usize = 12;
const TASKS: usize = 40;
/// How much of what a command printed is kept, and shown of one whose exit code says it passed.
const LINES: usize = 20;
const LINES_IF_PASSED: usize = 3;
const CHARS: usize = 1_500;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
enum Ended {
    Passed,
    Failed,
    /// A pipe or a `;` hid the exit code: only the output tells.
    Hidden,
}

/// One check, and the files it ran on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Check {
    command: String,
    /// The checks of that line alone (`CheckCall::again`), and where it began.
    #[serde(default)]
    again: Option<String>,
    #[serde(default)]
    dir: PathBuf,
    #[serde(default)]
    tests: bool,
    /// By an earlier verifier, not the worker.
    by_verifier: bool,
    /// `FilesNow::id`.
    files: String,
    commit: String,
    clean: bool,
    ended: Ended,
    /// With the wait for a permission, if it asked for one.
    seconds: i64,
    /// The end of what it printed.
    output: String,
    at: i64,
}

/// A line of checks to run once more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Again {
    pub line: String,
    pub dir: PathBuf,
}

#[derive(Debug)]
struct Running {
    files: JoinHandle<Option<FilesNow>>,
    since: i64,
}

#[derive(Debug)]
pub(super) struct Proven {
    rt: Arc<Runtime>,
    worktrees: Arc<Worktrees>,
    /// On disk: a check that a daemon restart cut short starts over, and needs it then most.
    file: InFlightFile<Vec<Check>>,
    /// The files as each running command found them, by run and call.
    started: Mutex<HashMap<(String, String), Running>>,
}

/// The last `lines` of `text` that say something.
fn end_of(text: &str, lines: usize) -> String {
    let all: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
    let end = all[all.len().saturating_sub(lines)..].join("\n");
    let skip = end.chars().count().saturating_sub(CHARS);
    end.chars().skip(skip).collect()
}

/// Whether `place` is part of the worktree `own`. A copy of the repository inside it is not.
pub(super) fn belongs(place: &Path, own: &Path) -> bool {
    let Ok(real_own) = std::fs::canonicalize(own) else {
        return false;
    };
    // Of a name that is no directory, such as a target or a file, only where it leads counts.
    let Ok(real) = std::fs::canonicalize(place).map_err(drop) else {
        return place.starts_with(own) || place.starts_with(&real_own);
    };
    if !real.is_dir() {
        return place.starts_with(own) || place.starts_with(&real_own);
    }
    real.starts_with(&real_own)
        && real
            .ancestors()
            .take_while(|dir| *dir != real_own)
            .all(|dir| !dir.join(".git").exists())
}

impl Proven {
    pub(super) fn new(rt: Arc<Runtime>, worktrees: Arc<Worktrees>) -> Arc<Self> {
        let file = InFlightFile::named(&rt.config.home, "checks-seen.json");
        file.load();
        Arc::new(Self {
            rt,
            worktrees,
            file,
            started: Mutex::default(),
        })
    }

    pub(super) fn listen(self: &Arc<Self>, bus: &Bus) -> Subscription {
        let me = Arc::clone(self);
        bus.on(move |seen: &CheckSeen| me.saw(seen))
    }

    fn saw(self: &Arc<Self>, seen: &CheckSeen) {
        let (run, call) = (&seen.run, &seen.call);
        let Some(task) = run.task_id.clone() else {
            return;
        };
        if !call.places.iter().all(|p| belongs(p, Path::new(&run.cwd))) {
            return;
        }
        let now = self.rt.clock.now_ms();
        let key = (run.id.clone(), call.key.clone());
        let mut started = self.started.lock().unwrap_or_else(PoisonError::into_inner);
        let files = || {
            let (me, dir) = (Arc::clone(self), run.cwd.clone());
            tokio::spawn(async move { me.worktrees.files_now(Path::new(&dir)).await })
        };
        let Some(end) = call.end.clone() else {
            let files = files();
            started.insert(key, Running { files, since: now });
            return;
        };
        let Some(before) = started.remove(&key) else {
            return;
        };
        // One command at a time: what is left of this run was never heard to end.
        started.retain(|(r, _), _| *r != run.id);
        drop(started);
        let after = files();
        let (me, call) = (Arc::clone(self), call.clone());
        let by_verifier = run.role == RunRole::Verifier;
        let edits = call.edits;
        // It may be the edit that failed, and no test ever ran.
        if edits && !end.ok {
            return self.forget(&task, &call.command);
        }
        tokio::spawn(async move {
            let was = before.files.await.ok().flatten();
            // It changed files, or someone did meanwhile: what it looked at is not known, unless
            // the line itself changed them first.
            if let Ok(Some(is)) = after.await
                && (edits || was.is_some_and(|w| w.id == is.id))
            {
                me.keep(
                    &task,
                    Check {
                        command: call.command,
                        again: call.again,
                        dir: call.dir,
                        tests: call.tests,
                        by_verifier,
                        files: is.id,
                        commit: is.commit,
                        clean: is.clean,
                        ended: Ended::of(&end),
                        seconds: (now - before.since) / 1000,
                        output: end_of(&end.output, LINES),
                        at: now,
                    },
                );
            }
        });
    }

    fn forget(&self, task: &str, command: &str) {
        self.file.update(|m| {
            if let Some(checks) = m.get_mut(task) {
                checks.retain(|c| c.command != command);
            }
        });
    }

    fn keep(&self, task: &str, check: Check) {
        self.file.update(|m| {
            let checks = m.entry(task.to_owned()).or_default();
            // Its last word counts.
            checks.retain(|c| c.command != check.command);
            checks.push(check);
            let over = checks.len().saturating_sub(PER_TASK);
            checks.drain(..over);
            if m.len() > TASKS {
                let newest = |c: &[Check]| c.iter().map(|c| c.at).max();
                let oldest = m.iter().min_by_key(|(_, c)| newest(c));
                if let Some(id) = oldest.map(|(id, _)| id.clone()) {
                    m.remove(&id);
                }
            }
        });
    }

    /// The newest line of tests a worker of `task` ran, to run again.
    pub(super) fn tests_of(&self, task: &str) -> Option<Again> {
        let seen = self.file.get(task)?;
        let theirs = seen.into_iter().filter(|c| c.tests && !c.by_verifier);
        let newest = theirs.max_by_key(|c| c.at)?;
        Some(Again {
            line: newest.again?,
            dir: newest.dir,
        })
    }

    /// The daemon ran `again` itself, on the files now in `dir`.
    pub(super) async fn ran(
        &self,
        task: &str,
        dir: &Path,
        again: Again,
        run: &CommandResult,
        since: i64,
    ) {
        let Some(files) = self.worktrees.files_now(dir).await else {
            return;
        };
        let now = self.rt.clock.now_ms();
        let check = Check {
            command: again.line.clone(),
            again: Some(again.line),
            dir: again.dir,
            tests: true,
            by_verifier: false,
            files: files.id,
            commit: files.commit,
            clean: files.clean,
            ended: if run.ok { Ended::Passed } else { Ended::Failed },
            seconds: (now - since) / 1000,
            output: end_of(&run.output, LINES),
            at: now,
        };
        self.keep(task, check);
    }

    /// The checks seen on the files now in `dir`, also those of other tasks: a parent that took in
    /// its last subtask has the very files that subtask was tested with.
    pub(super) async fn on(&self, dir: &Path) -> Vec<Check> {
        let mut checks: Vec<Check> = self.file.all().into_values().flatten().collect();
        if checks.is_empty() {
            return checks;
        }
        let Some(files) = self.worktrees.files_now(dir).await else {
            return Vec::new();
        };
        checks.retain(|c| c.files == files.id);
        checks.sort_by_key(|c| std::cmp::Reverse(c.at));
        let mut seen = HashSet::new();
        // Its last word counts.
        checks.retain(|c| seen.insert(c.command.clone()));
        checks.truncate(PER_TASK);
        checks.reverse();
        checks
    }
}

/// For the task's log.
pub(super) fn noted(seen: &[Check]) -> String {
    let all: Vec<String> = seen
        .iter()
        .map(|c| {
            let dirty = if c.clean {
                ""
            } else {
                " with uncommitted work"
            };
            let commit: String = c.commit.chars().take(9).collect();
            format!("{} (at {commit}{dirty})", c.line())
        })
        .collect();
    format!(
        "Quoll itself saw these checks end on the files being verified:\n{}",
        all.join("\n")
    )
}

/// A verifier ran the slow file by itself where the brief ruled out only the suite's command (real
/// Claude, 12/24).
const NOT_YOURS: &str = "Tests that the brief leaves to another task, the slow part of a suite by itself too, are not yours to run: judge the criterion from the code and the other tests.";

const TITLE: &str = "## Checks already run on these files";

/// The commands that [`section`] told a verifier it need not run again.
pub(super) fn told_in(brief: &str) -> Vec<String> {
    let seen = brief.split_once(TITLE).map_or("", |(_, s)| s);
    let seen = seen.split_once("\n## ").map_or(seen, |(s, _)| s);
    let named = |l: &str| Some(l.strip_prefix("- `")?.split_once("`: ")?.0.to_owned());
    seen.lines().filter_map(named).collect()
}

/// For the verifier's brief.
pub(super) fn section(seen: &[Check]) -> String {
    if seen.is_empty() {
        return format!(
            "{TITLE}\n\nQuoll has no record of any. What the evidence says about tests is the worker's word; where a criterion rests on it, run that check once, as narrowly as it allows. {NOT_YOURS}"
        );
    }
    let all: Vec<String> = seen.iter().map(Check::told).collect();
    format!(
        "{TITLE}\n\nQuoll itself saw these commands end on these very files, here or in a subtask, and none has changed since. Do not run them again, nor the same tests another way: judge from this. Only where the exit code was hidden and the output below does not say itself that everything passed, run that one once. Anything else the evidence says about tests is the worker's word. Run yourself only what this leaves open, as narrowly as you can (the one test a criterion names, not the whole suite). {NOT_YOURS}\n\n{}",
        all.join("\n")
    )
}

impl Ended {
    const fn of(end: &CheckEnd) -> Self {
        match (end.ok, end.sure) {
            (false, _) => Self::Failed,
            (true, true) => Self::Passed,
            (true, false) => Self::Hidden,
        }
    }

    const fn says(self) -> &'static str {
        match self {
            Self::Passed => "passed (exit code 0)",
            Self::Failed => "failed",
            Self::Hidden => {
                "ended, but the way it was run hides the exit code: whether it passed shows only in its output"
            }
        }
    }
}

/// Whether a line of tests ended in a failure on these files.
pub(super) fn tests_failed(seen: &[Check]) -> bool {
    seen.iter().any(|c| c.tests && c.ended == Ended::Failed)
}

/// The tests among `seen` that show the files to work, for a sentence. `None`: none is sure to have
/// passed.
pub(super) fn tests_passed(seen: &[Check]) -> Option<String> {
    seen.iter()
        .rfind(|c| c.tests && c.ended == Ended::Passed)
        .map(|c| c.command.clone())
}

impl Check {
    fn line(&self) -> String {
        let words: Vec<&str> = self.command.split_whitespace().collect();
        let command = clip(&words.join(" "), 300);
        let by = if self.by_verifier {
            ", run by an earlier verifier"
        } else {
            ""
        };
        format!(
            "- `{command}`: {}, {} s{by}",
            self.ended.says(),
            self.seconds
        )
    }

    fn told(&self) -> String {
        let passed = self.ended == Ended::Passed;
        let output = end_of(&self.output, if passed { LINES_IF_PASSED } else { LINES });
        if output.is_empty() {
            return format!("{}.", self.line());
        }
        let output = output.replace('\n', "\n  ");
        format!(
            "{}. The end of its output:\n  ```\n  {output}\n  ```",
            self.line()
        )
    }
}

#[cfg(test)]
#[path = "proven_tests.rs"]
pub(super) mod tests;
