//! What the verifier of one version is told, and the total its verdict must have.

use captain_core::Run;
use captain_core::domains::runs::RunTrial;
use captain_core::domains::trials::TrialFull;
use captain_protocol::CaptainError;

use super::super::Trials;
use crate::domains::verify::service::findings;
use crate::domains::verify::service::told::{self, Told};

/// An earlier answer had settled what the brief said to ask first; one version lost a point for not
/// asking (real eval, 12/23).
const SETTLED: &str = "When the brief says to ask the person something first and the answer is already there (a decision page under \"Wiki\", or the person's words quoted here), the agent was right not to ask again: that is no fault and lowers nothing. Judge the result by the acceptance criteria.";

/// What a version is told not to do (`TRIAL_NOTE`), its verifier has to know: a task whose criteria
/// ask for a push, a pull request or a log entry failed in every version (exploratory HS116, 12/24).
const NOT_THEIRS: &str = "- The agent was told not to push, not to open a pull request and not to write to the task (its state, its log, evidence): several agents did this task apart from each other, and that follows once one result is chosen. So a criterion that asks for one of these holds when the work it is about is committed here. Leave what is missing of them out of the summary.";

/// As for the verifier of an ordinary task. Without it one version loses a point for what its
/// verifier could not look at, and another does not.
const CANNOT_LOOK: &str = "- A check that cannot run here (no network to install a tool, a tool that is missing) is not the work's failure: never estimate its result by hand; judge that criterion from the rest of what you read, and say in the summary that the check was not run here.\n- A criterion about how a page looks or behaves: do not start a Chrome of your own; use `curl` on a server and stop every server you start. If that does not show it, the criterion does not count as met, and the summary says that it could not be checked, not that the work is wrong.";

/// How the frozen task heads what an approved plan holds it to (`plans/decided.rs`). An ordinary check
/// holds the work against that since 12/24; judged by the criteria only, the version that broke it
/// could win (exploratory HS164).
const DECIDED: &str = "\n## Decided with the person\n";
const DECIDED_RULE: &str = "The person approved the lines under \"Decided with the person\" in the task above. They are no criteria and take no place in the total. But work that goes against one is at most partial, even when every criterion holds and even when the brief asks for it: say in the summary which one, and what the work does instead. Only the person's own words, quoted here, change one.";

impl Trials {
    pub(super) fn version_brief(
        &self,
        full: &TrialFull,
        version: &RunTrial,
        commands: &[String],
    ) -> Result<String, CaptainError> {
        let (acceptance, told) = self.scored_on(full, version)?;
        Ok(verifier_brief(
            &full.brief_snapshot,
            &acceptance,
            &told,
            &full.trial.base_sha,
            commands,
        ))
    }

    /// Refuses a verdict out of another total than every version of the trial is scored on.
    pub(super) fn check_total(&self, run: &Run, total: Option<i64>) -> Result<(), CaptainError> {
        let (Some(trial_id), Some(variant)) = (run.trial_id.clone(), run.variant) else {
            return Ok(());
        };
        let full = self.store.query(|c| c.trial_get(&trial_id))?;
        let (acceptance, told) = self.scored_on(&full, &RunTrial { trial_id, variant })?;
        findings::check_version_total(&acceptance, told.messages, total)
    }

    /// The acceptance criteria the trial froze and what the person told the version. No criteria
    /// when the task's changed since: the snapshot holds them only inside its text.
    fn scored_on(
        &self,
        full: &TrialFull,
        version: &RunTrial,
    ) -> Result<(String, Told), CaptainError> {
        let id = &full.trial.task_id;
        let (now, told) = self.store.query(|c| {
            Ok((
                c.task_get(id)?.task.task.acceptance,
                told::to_version(c, id, version)?,
            ))
        })?;
        let now = now.trim();
        // As `task.brief` writes it.
        let frozen = !now.is_empty()
            && full
                .brief_snapshot
                .split_once(&format!("## Done when\n\n{now}"))
                .is_some_and(|(_, rest)| rest.is_empty() || rest.starts_with("\n\n"));
        Ok((
            if frozen {
                now.to_owned()
            } else {
                String::new()
            },
            told,
        ))
    }
}

/// The frozen task, how to look at the change, how to report. It never says which model did the
/// work (§21.2).
fn verifier_brief(
    snapshot: &str,
    acceptance: &str,
    told: &Told,
    base_sha: &str,
    commands: &[String],
) -> String {
    let ran = if commands.is_empty() {
        "- No verify commands are configured for this repository.".to_owned()
    } else {
        format!(
            "- These already passed here: {}.",
            commands
                .iter()
                .map(|c| format!("`{c}`"))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };
    let answers_add_nothing = if told.section.is_empty() {
        ""
    } else {
        "The person's answer to a question of the agent says how to read the criteria; it is not one more."
    };
    [
        "# Verify a trial result".to_owned(),
        "An agent did this task in this directory (a git worktree). Judge whether the work meets every acceptance criterion. Do not change any file.".to_owned(),
        format!("## The task as the agent got it\n\n{snapshot}"),
        told.section.clone(),
        format!("## How to check\n- What changed: `git status`, `git log --oneline {base_sha}..HEAD`, `git diff {base_sha}` (includes uncommitted work).\n{ran}\n{CANNOT_LOOK}\n{NOT_THEIRS}"),
        "## Report".to_owned(),
        findings::WHAT_COUNTS.to_owned(),
        findings::count(acceptance, told.messages > 0).unwrap_or_default(),
        answers_add_nothing.to_owned(),
        SETTLED.to_owned(),
        if snapshot.contains(DECIDED) { DECIDED_RULE } else { "" }.to_owned(),
        findings::older_failures(base_sha),
        "`capi verdict record --result <pass|partial|fail> --passed <criteria met> --total <criteria> --summary \"<one line per criterion that does not hold, with why; or: all N criteria hold>\"`".to_owned(),
        "pass = every criterion holds; partial = some do; fail = none do, or the work is missing. Judge only what the criteria and the person's quoted requests say. You may run the code to check it; do not change, create or commit any file in this directory: a verifier that changed it has its verdict thrown away. Always record a verdict before you stop.".to_owned(),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join("\n\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_person_decided_holds_for_a_version_too() {
        let brief = |task: &str| verifier_brief(task, "", &Told::default(), "abc123", &[]);
        let decided = "# Add login\n\n## Decided with the person\n\n…\n\n- EUR only";
        assert!(brief(decided).contains(DECIDED_RULE));
        assert!(!brief("# Add login").contains(DECIDED_RULE));
    }

    #[test]
    fn it_names_no_model_and_says_what_the_total_is() {
        let brief = |told: &Told| {
            verifier_brief(
                "# Add login\n\n## Done when\n\n- a form\n- a test",
                "- a form\n- a test",
                told,
                "abc123",
                &["pnpm test".into()],
            )
        };
        let b = brief(&Told::default());
        assert!(b.contains("git diff abc123"));
        assert!(b.contains("`pnpm test`"));
        assert!(b.contains("--total is 2. "), "{b}");
        assert!(b.contains("right not to ask again"), "{b}");
        assert!(b.contains("told not to push"), "{b}");
        assert!(b.contains("is not the work's failure"), "{b}");
        for m in ["opus", "sonnet", "haiku", "model"] {
            assert!(!b.to_lowercase().contains(m), "{m}");
        }
        let b = brief(&Told {
            section: "## What the person told".into(),
            messages: 0,
        });
        assert!(b.contains("--total is 2. ") && b.contains("it is not one more"));
        let b = brief(&Told {
            section: "## What the person told".into(),
            messages: 1,
        });
        assert!(b.contains("--total is 2, plus one for each"), "{b}");
    }
}
