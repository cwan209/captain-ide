use super::*;

/// The shape Luke's card had, with made-up names: one paragraph, a failure older than the change.
const OLD: &str = "Verification of \"Turn on (beta) flags\" partial (2/3):\nCriterion 2 does not hold as written: the repository-wide formatter check flags 5 files this branch does not touch (flags/shop/banner.tf, modules/flag/variables.tf, modules/segment/variables.tf), so it is a pre-existing failure, not the change; shop.tf itself passes. The plan was not run here (no network, e.g. for providers). Criteria 1 and 3 hold: v1.2 is on.";

#[test]
fn an_old_paragraph_opens_with_one_sentence_and_folds_the_rest() {
    let r = read(OLD);
    assert!(
        r.lead
            .starts_with("Criterion 2 does not hold as written: the repository-wide")
    );
    assert!(r.lead.ends_with("does not touch…"), "{}", r.lead);
    assert!(r.lead.chars().count() <= LEAD + 1);
    assert_eq!(r.score.as_deref(), Some("3 条完成条件里 2 条通过。"));
    assert!(r.checks.is_empty() && !r.unsure);
    let lines: Vec<&str> = r.details.lines().collect();
    assert_eq!(lines.len(), 3, "{lines:?}");
    assert_eq!(
        lines[1],
        "The plan was not run here (no network, e.g. for providers)."
    );
    assert!(!r.lead.contains("Verification of") && !r.details.contains("Verification of"));
}

#[test]
fn a_line_per_criterion_comes_failures_first() {
    let r = read(
        "Verification of \"Add login\" partial (1/3):\nThe login test fails.\n- [pass] page exists\n- [unchecked] deploys: no network\n- [fail] tests pass:\n  2 of 14 fail\nDetails: `cargo test`\nlogin::wrong_password",
    );
    assert_eq!(r.lead, "3 条里有 1 条没过，1 条没查成。");
    let marks: Vec<_> = r.checks.iter().map(|c| c.mark).collect();
    assert_eq!(marks, [Mark::Fail, Mark::Unchecked, Mark::Pass]);
    assert_eq!(r.checks[0].text, "tests pass: 2 of 14 fail");
    assert_eq!(
        r.details,
        "The login test fails.\n\n`cargo test`\nlogin::wrong_password"
    );
    assert_eq!((r.score, r.unsure), (None, false));
}

/// The verifier's own sentence stays when the lines leave something out, or the goal was missed.
#[test]
fn counts_replace_the_sentence_only_when_they_tell_the_whole_result() {
    let lead = |score: &str, said: &str| {
        read(&format!(
            "Verification of \"t\" partial ({score}):\n{said}\n- [pass] builds\n- [fail] tests: one fails"
        ))
        .lead
    };
    assert_eq!(lead("1/2", "A test fails."), "2 条里有 1 条没过。");
    assert_eq!(lead("1/3", "A test fails."), "A test fails.");
    let goal = "Goal not reached: nothing was deleted.";
    assert_eq!(lead("1/2", goal), goal);
}

#[test]
fn nothing_failed_only_when_the_lines_account_for_every_criterion() {
    let body = |score: &str, summary: &str| {
        read(&format!(
            "Verification of \"t\" partial ({score}):\n{summary}"
        ))
    };
    let s = "Could not open the page.\n- [pass] builds\n- [unchecked] opens: no network";
    assert!(body("1/2", s).unsure);
    assert!(!body("1/3", s).unsure);
    assert!(!body("1/2", &format!("Goal not reached: {s}")).unsure);
    assert!(!body("1/2", &format!("{s}\n- [FAIL] lint")).unsure);
}

#[test]
fn a_failed_command_and_disagreeing_verifiers_read_short() {
    let r = read("Verification of \"t\" fail:\n`make lint` failed:\nbad line 3\n(exit code 2)");
    assert_eq!(
        r.lead,
        "检查命令 `make lint` 没过，最后输出：\n`bad line 3`"
    );
    assert_eq!(r.score, None);
    assert!(r.details.contains("exit code 2"));
    let r = read(
        "Verifiers disagree on \"t\":\n- haiku: pass 2/2: all 2 criteria hold\n- opus: partial 1/2: No tests.\n- [fail] tests\nDecide: `capi task set t_1 --intent done`, or send it back to the worker.",
    );
    let lines: Vec<&str> = r.checks.iter().map(|c| c.text.as_str()).collect();
    assert_eq!(lines, ["opus 1/2", "haiku 2/2"]);
    assert!(!r.details.contains("capi"));
}

#[test]
fn a_long_criterion_is_cut_and_the_whole_text_is_behind_the_click() {
    let long = "很长的理由".repeat(40);
    let r = read(&format!(
        "Verification of \"t\" fail (0/1):\n不行。\n- [fail] 测试：{long}"
    ));
    assert!(r.checks[0].text.ends_with('…'));
    assert!(r.details.contains(&long));
}

#[test]
fn a_long_question_keeps_its_start_and_its_last_sentence() {
    assert_eq!(squeeze("Which database?"), None);
    let long = format!(
        "First.\n{}\nWhich one do you want?",
        "Some more words. ".repeat(60)
    );
    let s = squeeze(&long).unwrap_or_default();
    assert!(
        s.starts_with("First.\n") && s.ends_with("Which one do you want?"),
        "{s}"
    );
    assert!(s.chars().count() < 500, "{s}");
}

/// In use, 12/24: the mark stood alone under the list, and the last sentence was drawn as part of
/// the list's last point.
#[test]
fn a_folded_list_ends_before_the_last_sentence() {
    let more = "Later ones follow. ".repeat(40);
    let long = format!(
        "Three start at once:\n\n- lint\n- unit tests\n- docs\n- release\n- site\n\n{more}Merge by hand."
    );
    let s = squeeze(&long).unwrap_or_default();
    assert!(s.contains("- unit tests\n- docs"), "{s}");
    assert!(s.ends_with(" …\n\nMerge by hand."), "{s}");
    let code = format!("Run:\n```\na\nb\nc\nd\ne\nf\n```\n{more}Merge by hand.");
    let s = squeeze(&code).unwrap_or_default();
    assert!(s.ends_with("\n…\n```\n\nMerge by hand."), "{s}");
}

/// Real app, 12/22 (exploratory G35): English in the Chinese app, cut before the reason.
#[test]
fn work_on_another_branch_says_so_first() {
    let r = read(
        "Verification of \"X\" fail:\nNothing was checked: /Users/me/.captain/worktrees/app/t_1 is on branch feature/person, not on captain/t_1, and the 2 commit(s) captain/t_1 lacks are not this task's. Only captain/t_1 is delivered. Finish or abort what is under way, put this task's own work on that branch (nobody else's commits; nothing, if it changed nothing), and leave it checked out.",
    );
    assert!(
        r.lead
            .starts_with("没有验收：任务的文件夹停在分支 `feature/person` 上")
            && r.lead.contains("那里的 2 个提交不是这个任务做的。\n"),
        "{}",
        r.lead
    );
    assert!(r.details.starts_with(NOT_LOOKED_AT) && r.checks.is_empty());
    super::super::daemon_text::testkit::daemon_writes(&[(
        "verify/service/off_branch.rs",
        &[NOT_LOOKED_AT, "{why}. Only "],
    )]);
}

/// Real Claude, 12/23: the cut left what was found and hid what was missing.
#[test]
fn a_line_that_could_not_be_checked_keeps_its_end() {
    let long = format!(
        "versions have links: {}one link is dead",
        "found, ".repeat(40)
    );
    let r = read(&format!(
        "Verification of \"t\" partial (1/2):\nOne link.\n- [pass] {long}\n- [unchecked] {long}"
    ));
    assert_eq!(r.checks[0].text, long);
    // One that holds needs no more than its name.
    assert!(r.checks[1].text.ends_with('…'));
}

/// Folded under the click, in English, a worker's question went unseen.
#[test]
fn a_worker_that_stopped_instead_of_mending_it_says_so_first() {
    let body = |found: &str, last: &str| {
        read(&format!(
            "Verification of \"t\" partial (1/2):\n{found}\n\n{STOPPED}\n{last}"
        ))
    };
    let lines = "A test fails.\n- [pass] builds\n- [fail] tests: one fails";
    let r = body(lines, "Which linter\ndo you want?");
    assert_eq!(
        r.lead,
        "2 条里有 1 条没过。\n执行者没有改好就停了，它最后说：Which linter do you want?"
    );
    assert_eq!(r.checks.len(), 2);
    assert!(!r.details.contains("Its worker"), "{}", r.details);
    assert!(body(lines, "").lead.ends_with("没有改好就停了。"));
    let long = "word ".repeat(80);
    assert!(body("One fails.", &long).details.ends_with(long.trim()));
    crate::views::asks::daemon_text::testkit::daemon_writes(&[(
        "scheduler/still_failing.rs",
        &[STOPPED],
    )]);
}

/// "`make test` failed:" and nothing after it; that the agent had given up was nowhere.
#[test]
fn a_failed_command_says_what_it_printed_and_that_the_agent_stopped() {
    let r = read(
        "Verification of \"t\" fail (failed check 3; fixes are not converging, so this comes to you):\n`make test` failed:\nrunning\none\n\ntwo `x`\nmake: *** [test] Error 1\n\n(exit code 2)",
    );
    assert_eq!(
        r.lead,
        "检查命令 `make test` 没过，最后输出：\n`one`\n`two 'x'`\n`make: *** [test] Error 1`\n已经 3 次没过，agent 停下来等你决定。"
    );
    assert!(r.details.starts_with("`make test` failed:\nrunning") && r.checks.is_empty());
    let silent = read("Verification of \"t\" fail:\n`false` failed:\n(exit code 1)");
    assert_eq!(
        silent.lead,
        "检查命令 `false` 没过，最后输出：\n`(exit code 1)`"
    );
    crate::views::asks::daemon_text::testkit::daemon_writes(&[
        ("verify/service.rs", &["`{}` failed:\\n{}"]),
        (
            "verify/service/judge.rs",
            &["(failed check {rounds}; fixes are not converging"],
        ),
        ("verify/shell.rs", &["(exit code {})"]),
    ]);
}
