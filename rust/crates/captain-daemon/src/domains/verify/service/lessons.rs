//! The lessons a task's agents got, as its verifier checks them (Luke 12/24: how can we be sure they
//! are used?). They are no acceptance criteria and take no place in the score, but one that was not
//! followed, without a reason, keeps the task from passing. A lesson may be wrong, as nobody looked
//! at it before: the worker's reason, the task and the code all win over it.

use captain_core::domains::lessons::Lesson;
use captain_core::{Task, VerdictResult};
use captain_protocol::{CaptainError, ErrorCode};

use super::{RecordParams, Verify};
use crate::domains::lessons::giving;

/// How the report treats them; [`check`] holds a verdict to it.
const REPORT: &str = "Besides the criteria, check each lesson listed above. They are no criteria: they take no place in --passed and --total, and one that was followed or does not apply gets no `- [...]` line. For each one, decide:\n\
- does not apply: this change has nothing to do with it. Most do not, so do not look for ways in which one might;\n\
- set aside: the agent gave a reason in its evidence or a commit message, or the task, the person's words or the code say otherwise. Any reason that is not plainly untrue will do;\n\
- followed: the work shows it;\n\
- not followed: it applies, the work goes against it, and nobody said why. Only then add the line `- [fail] lesson \"<its title>\": <what goes against it, and that the worker may instead say in its evidence why it does not apply>`. The result is then at most partial, even when every criterion holds.\n\
When you cannot tell, it counts as set aside.\n\n\
Under Details, account for each with one line: `Lesson <number>, <its title>: <followed | does not apply | set aside | not followed>, <why, in a few words>`. The summary has these lines also when all criteria hold.";

/// The brief's section about them, or nothing.
pub(super) fn section(given: &[Lesson]) -> String {
    if given.is_empty() {
        return String::new();
    }
    let lines: Vec<String> = given
        .iter()
        .enumerate()
        .map(|(i, l)| {
            let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
            format!("{}. **{}** {}", i + 1, words(&l.title), words(&l.body))
        })
        .collect();
    format!(
        "## Lessons the agents were given\n\nNoted when earlier tasks in this repository were finished.\n\n{}\n\n{REPORT}",
        lines.join("\n")
    )
}

/// Which of `word` 1 to `count` a summary in small letters does not name.
pub(super) fn unnamed(summary: &str, word: &str, count: usize) -> Vec<usize> {
    let named = |n: &usize| {
        let name = format!("{word} {n}");
        summary.match_indices(&name).any(|(at, _)| {
            let after = summary
                .get(at + name.len()..)
                .and_then(|s| s.chars().next());
            !after.is_some_and(|c| c.is_ascii_digit())
        })
    };
    (1..=count).filter(|n| !named(n)).collect()
}

/// Refuses a verdict that leaves a lesson out, or passes the task over one that was not followed.
fn check(given: usize, p: &RecordParams) -> Result<(), CaptainError> {
    let summary = p.summary.to_lowercase();
    let missing: Vec<String> = unnamed(&summary, "lesson", given)
        .iter()
        .map(ToString::to_string)
        .collect();
    let refused = |why: String, hint: &str| {
        Err(CaptainError::new(ErrorCode::Validation, why)
            .with_hint(format!("nothing was recorded: {hint}")))
    };
    if !missing.is_empty() {
        return refused(
            format!(
                "the summary does not say what became of lesson {}",
                missing.join(", ")
            ),
            "add a line `Lesson <number>, <its title>: <followed | does not apply | set aside | not followed>, <why>` for each under Details and record the verdict again",
        );
    }
    let broken = summary.contains("[fail] lesson");
    if given > 0 && broken && p.result == VerdictResult::Pass {
        return refused(
            "a lesson was not followed, so the task does not pass".into(),
            "record partial, or take the line out when there was a reason",
        );
    }
    Ok(())
}

impl Verify {
    pub(super) fn given(&self, task: &Task) -> Result<Vec<Lesson>, CaptainError> {
        giving::given(&self.rt, &self.store, &task.id)
    }

    pub(super) fn accounts_for_lessons(
        &self,
        task: &Task,
        p: &RecordParams,
    ) -> Result<(), CaptainError> {
        check(self.given(task)?.len(), p)
    }
}

#[cfg(test)]
#[path = "lessons_tests.rs"]
mod tests;
