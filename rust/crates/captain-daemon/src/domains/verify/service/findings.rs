//! What a verdict's summary says criterion by criterion. The verifier writes one line for each
//! (`brief.rs` asks for the shape) because the person reads the summary on a card: Luke 12/22 got
//! one paragraph of 18 lines, about a failure that was there before the change. The desktop card
//! (`captain-desktop` `views/asks/verdict.rs`) reads the same lines.

use captain_core::{Verdict, VerdictResult};

/// The shape of a summary, as the brief asks for it.
pub(super) const SHAPE: &str = "The person reads the summary on a small card, so keep this shape, one line each, in the language the acceptance criteria are written in (the words in brackets stay English):\n\n\
<what does not hold or could not be checked: one sentence, at most 25 words>\n\
- [fail] <the criterion in a few words>: <why, one short sentence>\n\
- [unchecked] <the criterion in a few words>: <why it could not be checked>\n\
- [pass] <the criterion in a few words>\n\
Details: <what shows it: commands, files, output; notes>\n\n\
One `- [...]` line for every criterion; the paths, numbers and reasoning go under Details, once. Do not repeat the task's title or the score. When every criterion holds and there is nothing to remark, the whole summary is: all N criteria hold. Pass it in single quotes, with ’ for an apostrophe, so line breaks and backticks stay as they are.";

/// A criterion nobody could check is not a pass, and not the work's failure either.
pub(super) const UNCHECKED: &str = "[unchecked] is only for a criterion that neither a check nor reading the work and its evidence can settle. It does not count as met, so the result is partial, and the person decides.";

/// When a failing check is not the work's failure (Luke 12/22: a repository-wide formatter check
/// named five files the branch never touched). It must be shown, so a real failure stays one.
pub(super) fn older_failures(base: &str) -> String {
    format!(
        "A failing check is the work's failure unless you show that it fails the same way without this change. There are two ways to show it: a tool that judges each file by itself (a formatter, a linter) complains only about files that `git diff --name-only {base}` does not list, and the change does not touch that tool's settings or version; or you ran the same check on a copy of {base} (`git archive`, into your temporary directory) and the same cases fail there. Then judge the criterion on what the check says about this change: it can be [pass], with \"already failed before this change\" and how you know on its line. A test can fail in an untouched file because of this change, so an untouched file alone proves nothing for tests. When you did not show it, or when the task is to fix that very failure, it is [fail]."
    )
}

/// True for a verdict that is not a pass only because criteria could not be checked. Strict: the
/// criteria met and the unchecked ones must add up to all of them, so a failure the summary does
/// not list still counts as one.
pub(super) fn nothing_failed(v: &Verdict) -> bool {
    let count = |mark: &str| {
        v.summary
            .lines()
            .filter(|l| l.trim_start().starts_with(mark))
            .count()
    };
    let unchecked = count("- [unchecked]");
    v.result == VerdictResult::Partial
        && unchecked > 0
        && count("- [fail]") == 0
        && !v.summary.contains("Goal not reached")
        && v.passed
            .zip(v.total)
            .is_some_and(|(p, t)| i64::try_from(unchecked).is_ok_and(|u| p + u == t))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn verdict(result: &str, passed: i64, summary: &str) -> Verdict {
        serde_json::from_value(json!({
            "id": "v", "taskId": "t", "runId": null, "verifierRunId": null, "stage": "verifier",
            "result": result, "summary": summary, "passed": passed, "total": 2, "createdAt": "a"
        }))
        .unwrap()
    }

    #[test]
    fn only_a_fully_accounted_partial_counts_as_nothing_failed() {
        let s =
            "Could not reach the test server.\n- [pass] builds\n- [unchecked] deploys: no network";
        assert!(nothing_failed(&verdict("partial", 1, s)));
        // A criterion is missing from the lines: something may have failed.
        assert!(!nothing_failed(&verdict("partial", 0, s)));
        assert!(!nothing_failed(&verdict("fail", 1, s)));
        let failed = format!("{s}\n- [fail] lint: two errors");
        assert!(!nothing_failed(&verdict("partial", 1, &failed)));
        let goal = format!("Goal not reached: {s}");
        assert!(!nothing_failed(&verdict("partial", 1, &goal)));
        assert!(!nothing_failed(&verdict(
            "partial",
            1,
            "lint does not pass"
        )));
    }
}
