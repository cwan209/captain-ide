//! What a verdict's summary says criterion by criterion. The verifier writes one line for each
//! (`brief.rs` asks for the shape) because the person reads the summary on a card: Luke 12/22 got
//! one paragraph of 18 lines, about a failure that was there before the change. An accepted failure
//! stood under Details only, below "[pass] All tests pass" (exploratory MR13, 12/23). The desktop card
//! (`captain-desktop` `views/asks/verdict.rs`) reads the same lines.

use captain_core::{Verdict, VerdictResult};
use captain_protocol::{CaptainError, ErrorCode};

/// The shape of a summary, as the brief asks for it.
pub(super) const SHAPE: &str = "The person reads the summary on a small card, so keep this shape, one line each, in the language the acceptance criteria are written in (the words in brackets stay English):\n\n\
<what does not hold or could not be checked: one sentence, at most 25 words>\n\
- [fail] <the criterion in a few words>: <why, one short sentence>\n\
- [unchecked] <the criterion in a few words>: <why it could not be checked>\n\
- [pass] <the criterion in a few words>\n\
Details: <what shows it: commands, files, output; notes>\n\n\
A criterion that holds only because the person accepted an exception says so in its own line and in the first one: `- [pass] tests pass, except login_test, which the person accepted`, never just `- [pass] tests pass`. The person reads no further than these lines.\n\n\
One `- [...]` line for every criterion; the paths, numbers and reasoning go under Details, once. Do not repeat the task's title or the score. When every criterion holds and there is nothing to remark, the whole summary is: all N criteria hold. Pass it in single quotes, with ’ for an apostrophe, so line breaks and backticks stay as they are.";

/// How many criteria the acceptance text lists, when it is nothing but numbered or dashed
/// items (and the lines that continue them), or a single sentence. A verifier split three criteria
/// into four or five (Mac mini 12/22), and the score on the card was out of the wrong total.
pub(super) fn listed(acceptance: &str) -> Option<usize> {
    let item = |l: &str| {
        let l = l.trim_start_matches(['-', '*', '•']);
        let n = l.trim_start_matches(|c: char| c.is_ascii_digit());
        l.starts_with(' ') || (n.len() < l.len() && n.starts_with(['.', ')', '、']))
    };
    let lines: Vec<&str> = acceptance
        .lines()
        .map(str::trim_end)
        .filter(|l| !l.trim().is_empty())
        .collect();
    let top = lines.iter().filter(|l| !l.starts_with([' ', '\t']));
    let items = top.clone().filter(|l| item(l)).count();
    match lines.as_slice() {
        [only] => one_sentence(only).then_some(1),
        // Prose, or a list under headings: the verifier reads those itself.
        _ => (items > 1 && items == top.count()).then_some(items),
    }
}

/// False when a line may hold several criteria ("1. builds 2. tests pass", "Builds. Tests pass.").
fn one_sentence(line: &str) -> bool {
    let line = line.trim();
    let ends = ['.', '。', '!', '！', '?', '？', ';', '；'];
    let body = line.trim_start_matches(|c: char| {
        c.is_ascii_digit() || c.is_whitespace() || "-*•.)、".contains(c)
    });
    let body = body.trim_end_matches(ends);
    let second = ["2.", "2)", "2、", "2）", "②"];
    !body.is_empty()
        && !body.contains(". ")
        && !body.contains(&ends[1..])
        && !second.iter().any(|m| body.contains(m))
}

/// What is a criterion and what is not, for a task's verifier and for that of an eval's version.
pub(crate) const WHAT_COUNTS: &str = "Count the acceptance criteria: only the items the task lists as its acceptance criteria (under \"Done when\"), plus what the person asked for in their own words where this brief quotes them. The rest of the brief is context: it tells you what the criteria and the goal mean. An instruction in it (do one part before the next, use this tool, keep it short) is not a criterion: it gets no line, no place in the count, no [fail] and no [unchecked], and not being able to tell whether the worker followed it is no reason for partial. When you see that the worker went against one, note it under Details. Where the brief says, below `For the agent`, how to check a criterion, check it that way: the criteria themselves are written for the person. For each criterion, decide from what you read whether it holds, then run the command below exactly once.";

/// The count as the brief states it, with the criteria themselves: next to the command that
/// reports them, a sentence from elsewhere in the brief is not taken for one (Y16).
pub(crate) fn count(acceptance: &str, person_asked: bool) -> Option<String> {
    let acceptance = acceptance.trim();
    if acceptance.is_empty() {
        return None;
    }
    let and = if person_asked {
        ", besides what the person asked for"
    } else {
        ""
    };
    let quoted: Vec<String> = acceptance.lines().map(|l| format!("> {l}")).collect();
    let all = format!("These are all of them{and}:\n\n{}", quoted.join("\n"));
    let Some(n) = listed(acceptance) else {
        return Some(all);
    };
    let (noun, plus) = (
        if n == 1 { "criterion" } else { "criteria" },
        if person_asked {
            ", plus one for each thing the person asked for"
        } else {
            ""
        },
    );
    Some(format!(
        "The task lists {n} acceptance {noun}: --total is {n}{plus}. An item with several parts is one criterion and one line; it holds only when all its parts do. {all}"
    ))
}

/// Refuses a verdict on more criteria than the task lists: whatever the verifier added is not
/// one, and would reach the person as a card. A lower total is left alone, and so is any total
/// once the person asked for something, or when the text does not say how many there are.
pub(super) fn check_total(
    acceptance: &str,
    person_asked: bool,
    total: Option<i64>,
) -> Result<(), CaptainError> {
    let (Some(n), Some(total), false) = (listed(acceptance), total, person_asked) else {
        return Ok(());
    };
    if i64::try_from(n).is_ok_and(|n| total <= n) {
        return Ok(());
    }
    Err(CaptainError::new(
        ErrorCode::Validation,
        format!(
            "--total is {total}, but the task lists {n} acceptance {}:\n{}",
            if n == 1 { "criterion" } else { "criteria" },
            acceptance.trim()
        ),
    )
    .with_hint("judge only these and record the verdict again: an instruction elsewhere in the brief is not a criterion, and an item with several parts is one"))
}

/// The same for one version of an eval, where the total must be exact: versions scored out of 4
/// and out of 7 can't be compared (real eval, 12/23). Each message the person sent that version
/// may hold one more criterion; an answer to its question only says how to read the listed ones.
pub(crate) fn check_version_total(
    acceptance: &str,
    messages: usize,
    total: Option<i64>,
) -> Result<(), CaptainError> {
    let (Some(n), Some(total)) = (listed(acceptance), total) else {
        return Ok(());
    };
    let most = n + messages;
    if usize::try_from(total).is_ok_and(|t| (n..=most).contains(&t)) {
        return Ok(());
    }
    let want = if messages == 0 {
        format!("{n}")
    } else {
        format!("{n}, plus one for each thing the person asked this version for (at most {most})")
    };
    Err(CaptainError::new(
        ErrorCode::Validation,
        format!(
            "--total is {total}, but it must be {want}: the task lists these acceptance criteria:\n{}",
            acceptance.trim()
        ),
    )
    .with_hint("judge every one of these and nothing else, then record the verdict again: an item with several parts is one, an instruction elsewhere in the brief is none"))
}

/// A criterion nobody could check is not a pass, and not the work's failure either.
/// Its second part: a suite that failed for want of credentials and of containers another run held was
/// counted against finished work, and its worker sent off to mend nothing (Luke 12/24).
pub(super) const UNCHECKED: &str = "[unchecked] is only for a criterion that neither a check nor reading the work and its evidence can settle. It does not count as met, so the result is partial, and the person decides. It is never for an instruction of the brief.\n\nA check that fails because something is missing or taken where you run it (credentials, Docker, the network, a service, a port or container another run holds) says nothing about the work, so it is never [fail]. The same goes for proof the worker did not record, such as an exit code: when you can get it here (run the command, open the page, take the screenshot), get it yourself: a round back to the worker for it costs far more. A script or command a criterion is about you run yourself: that the code reads right, or that the worker logged it as passed, leaves the criterion [unchecked] unless the records below show that run. That something wrong is refused is shown only when the right one, sent the same way, is accepted: otherwise your own request may have been at fault. Judge that criterion from the rest: the code, the narrower tests that do run, the output the worker recorded. When that does not settle it, it is [unchecked], and its line says \"could not be checked here\" and what was missing.";

/// When a failing check is not the work's failure (Luke 12/22: a repository-wide formatter check
/// named five files the branch never touched). It must be shown, so a real failure stays one.
pub(crate) fn older_failures(base: &str) -> String {
    format!(
        "A failing check is the work's failure unless you show that it fails the same way without this change. There are two ways to show it: a tool that judges each file by itself (a formatter, a linter) complains only about files that `git diff --name-only {base}` does not list, and the change does not touch that tool's settings or version; or you ran the cases that fail, by name and never a whole suite, on a copy of {base} (`git archive`, into your temporary directory) and they fail there too. A copy on which more fails than here cannot run them, so it shows nothing: do not try again. Then judge the criterion on what the check says about this change: it can be [pass], with \"already failed before this change\" and how you know on its line. A test can fail in an untouched file because of this change, so an untouched file alone proves nothing for tests. When you did not show it, though nothing the check needs was missing here, or when the task is to fix that very failure, it is [fail]."
    )
}

/// True for a verdict that is not a pass only because criteria could not be checked. Strict: the
/// criteria met and the unchecked ones must add up to all of them, so a failure the summary does
/// not list still counts as one.
pub(crate) fn nothing_failed(v: &Verdict) -> bool {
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
    fn a_plain_list_is_counted_and_anything_else_is_left_to_the_verifier() {
        assert_eq!(
            listed("1. builds\n2. tests pass\n   on Linux\n3) docs"),
            Some(3)
        );
        assert_eq!(
            listed("- builds\n  - with no warning\n\n- tests pass"),
            Some(2)
        );
        assert_eq!(listed("1、能编译\n2、测试通过"), Some(2));
        assert_eq!(listed("It builds and the tests pass."), Some(1));
        assert_eq!(listed("a.txt 到 h.txt 都在"), Some(1));
        assert_eq!(listed("1. it works"), Some(1));
        assert_eq!(listed("It builds. The tests pass."), None);
        assert_eq!(listed("文件都在；测试通过"), None);
        assert_eq!(listed("1. builds 2. tests pass"), None);
        assert_eq!(listed("- builds\n  - with no warning"), None);
        assert_eq!(listed("Backend:\n- builds\n- tests pass"), None);
        assert_eq!(listed("3 files changed\n- builds"), None);
        assert_eq!(listed(""), None);
    }

    #[test]
    fn a_total_above_the_listed_criteria_is_refused() {
        let one = "all eight files are there";
        let err = check_total(one, false, Some(2)).unwrap_err();
        assert_eq!(err.code(), ErrorCode::Validation);
        assert!(err.body.message.contains(one), "{}", err.body.message);
        for (acceptance, person_asked, total) in [
            (one, false, Some(1)),
            (one, false, None),
            // What the person asked for later counts too, and nobody counted it.
            (one, true, Some(2)),
            // Several sentences: the verifier splits them itself.
            ("It builds. The tests pass.", false, Some(3)),
            ("1. a\n2. b", false, Some(1)),
        ] {
            assert!(check_total(acceptance, person_asked, total).is_ok());
        }
    }

    #[test]
    fn a_version_is_scored_on_exactly_the_listed_criteria_and_what_it_was_asked() {
        let three = "1. a\n2. b\n3. c";
        let ok = |messages, total| check_version_total(three, messages, Some(total)).is_ok();
        assert!(ok(0, 3));
        assert!(!ok(0, 4) && !ok(0, 7) && !ok(0, 2) && !ok(0, -1));
        assert!(ok(1, 3) && ok(1, 4) && !ok(1, 5) && !ok(1, 2));
        assert!(check_version_total(three, 0, None).is_ok());
        // Nobody can say how many these are.
        assert!(check_version_total("It builds. The tests pass.", 0, Some(5)).is_ok());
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
