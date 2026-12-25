use super::super::said;
use super::super::testkit::{ask, daemon_writes, reads_well};
use super::*;

#[test]
#[allow(clippy::too_many_lines)] // one entry per card
fn the_cards_read_well() {
    reads_well(vec![
        (
            ask(
                "stuck",
                None,
                "Quoll could not start \"Add login\": \"Add login\" has no repository to run in: /w is not one. Fix: capi task set t_1 --repo <dir>. Fix it and change the task (or start it by hand); Quoll tries again only then, or after a daemon restart.",
            ),
            "/w is not one",
            Next::Start { leader: false },
        ),
        (
            ask(
                "stuck",
                None,
                "Quoll could not start the leader of \"Shop\": no such model. Fix it and change the task (or start it by hand); Quoll tries again only then, or after a daemon restart.",
            ),
            "no such model",
            Next::Start { leader: true },
        ),
        (
            ask(
                "stuck",
                None,
                "The verifier r_01a2 stopped without a verdict. Look at its output (`capi run log r_01a2`) and verify again (`capi task verify t_1`).\nThe others said:\n- opus: pass 2/2: fine",
            ),
            "- opus: pass 2/2: fine",
            Next::Verify,
        ),
        (
            ask(
                "stuck",
                None,
                "The verifier r_01a2 stopped without a verdict. It had got nowhere for a long time; its last command was `Bash: make test`. Look at its output (`capi run log r_01a2`) and verify again (`capi task verify t_1`).",
            ),
            "`Bash: make test`",
            Next::Verify,
        ),
        (
            ask(
                "stuck",
                None,
                "Verification of t_1 was cut short by a daemon restart and could not be finished or started again: no such model. Verify it again: `capi task verify t_1`.",
            ),
            "no such model",
            Next::Verify,
        ),
        (
            ask(
                "stuck",
                None,
                "\"Add login\" does not merge into captain/t_9 (branch captain/t_1): conflicts in src/a.rs, src/b.rs. A worker already tried to resolve it 2 time(s). Tasks cut from captain/t_9 now will not have this work. Restart its worker with what to keep (`capi run start t_1` after reopening it), or resolve it by hand; it merges on the next finish.",
            ),
            "- src/a.rs\n- src/b.rs",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                None,
                "\"Add login\" does not merge into main (branch captain/t_1): git said: fatal: not something we can merge. Tasks cut from main now will not have this work. Restart its worker with what to keep (`capi run start t_1` after reopening it), or resolve it by hand; it merges on the next finish.",
            ),
            "fatal: not something we can merge",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                None,
                "\"Add login\" (branch captain/t_1) has its own PR, and it conflicts with another finished subtask of this plan: conflicts in src/a.rs, src/b.rs. Whichever of the two PRs merges second will conflict on GitHub. Pick which goes first, record it (`capi task block <first> t_1`), reopen this one (`capi task set t_1 --intent todo --expect-version <v>`) and tell its worker to merge the first one's branch into its own and resolve the conflict; its PR then contains both. Until then captain/t_9, where Quoll collects the whole plan's work for the last check, lacks this subtask.",
            ),
            "- src/a.rs\n- src/b.rs",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                None,
                "\"Add login\" (branch captain/t_1) is stacked on the PR of captain/t_2, which was changed since, and the two conflict: conflicts in src/a.rs. A worker already tried to resolve it 2 time(s). The order is settled: reopen this one (`capi task set t_1 --intent todo --expect-version <v>`) and tell its worker to run `git merge captain/t_2` and resolve it. Never merge this one into the one below it.",
            ),
            "- src/a.rs\n",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                None,
                "Trial tr_1 variant 2 was picked, but task t_1 did not carry on from it: version conflict. Its branch holds the picked work; check the task (capi task get t_1) and set its intent yourself, or pick again.",
            ),
            "version conflict",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                None,
                "Quoll stopped while variant 2 of trial tr_1 was being picked, and could not finish it now: disk full. Nothing was deleted. Pick it again in the trial of task t_1.",
            ),
            "disk full",
            Next::OpenTask,
        ),
        // Checked, then moved out of the tree that would have delivered it.
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. Its commits are only on the branch captain/t_1, not in main.",
            ),
            "captain/t_1",
            Next::Offer,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" was marked done without passing verification. Its commits are only on the branch captain/t_1, not in main.",
            ),
            "captain/t_1",
            Next::Offer,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" was marked done without passing verification. Its commits are only on the branch captain/t_1, not in main. Added since you were asked: `abc1234` \"log in twice\"",
            ),
            "`abc1234` \"log in twice\"",
            Next::Offer,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" was marked done without passing verification. Its commits are only on the branch captain/t_1, not in main. Unfinished subtasks keep their commits on their own branches: \"Form\" (captain/t_2)",
            ),
            "\n\"Form\" (captain/t_2)",
            Next::Offer,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" was marked done without passing verification. Unfinished subtasks keep their commits on their own branches: \"Form\" (captain/t_2)",
            ),
            "\n\"Form\" (captain/t_2)\n",
            Next::OpenTask,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" was marked done without passing verification. Pushed captain/t_1, but gh could not open a PR: not signed in",
            ),
            "not signed in",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. Could not push captain/t_1 to origin: remote: denied\n\nfatal: no access",
            ),
            "remote: denied fatal: no access",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. Pushed captain/t_1, but gh could not open a PR: not signed in",
            ),
            "not signed in",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. There is no PR host, so Quoll merges a finished tree into main itself, but /w/app has uncommitted changes. captain/t_1 is left unmerged and the next tree would start without it. Commit or stash them, then: git -C /w/app merge --ff-only captain/t_1",
            ),
            "\ngit -C /w/app merge --ff-only captain/t_1",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but /w/app has uncommitted changes, which Quoll never touches. Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. Commit or stash your changes, then run: git -C /w/app merge --no-edit captain/t_1",
            ),
            "\ngit -C /w/app merge --no-edit captain/t_1",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. /w/app has files that are not in git and that this work also adds: notes.txt, .env. Move them away first, or merging replaces them for good. Then run: git -C /w/app merge --no-edit captain/t_1",
            ),
            "notes.txt, .env",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but /w/app has uncommitted changes, which Quoll never touches. Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. /w/app has files that are not in git and that this work also adds: notes.txt, .env. Move them away first, or merging replaces them for good. Commit or stash your changes, then run: git -C /w/app merge --no-edit captain/t_1",
            ),
            "notes.txt, .env",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but it changes the same lines as other work that landed there first: conflicts in src/a.rs, b.rs. An agent already tried to fix it 3 time(s). Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. Reopen the task and say which side to keep, or merge it yourself: git -C /w/app merge --no-edit captain/t_1",
            ),
            "\n- src/a.rs\n- b.rs\n",
            Next::OpenTask,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but together with the other work that landed there first, `make test` fails. An agent already tried to fix it 3 time(s). Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. Reopen the task and say what to do. The command said:\n2 tests failed: the light is on fire",
            ),
            "```\n2 tests failed: the light is on fire\n```",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but main kept getting new commits while Quoll was merging. Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. To merge it: git -C /w/app merge --no-edit captain/t_1",
            ),
            "\ngit -C /w/app merge --no-edit captain/t_1",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but the task was archived before its turn came, and other work landed on main first. Quoll merges it once the task is unarchived and you choose Try again. Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. To merge it: git -C /w/app merge --no-edit captain/t_1",
            ),
            "\ngit -C /w/app merge --no-edit captain/t_1",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but its branch also holds work of a tree that is not finished; what was moved from there was built on it, and merging would bring it into main too: \"Old\" › \"First\". Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. To wait, choose Try again once \"Old\" is finished. To merge it all now: git -C /w/app merge --no-edit captain/t_1",
            ),
            "\n\"Old\" › \"First\"\n",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but main was rewritten while the task ran. Its branch still has commits that are no longer in main, and merging would bring them back: 1a2b3c4 \"Add keys\", 5d6e7f8 \"wip is on fire\". Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. To land only the task's own commits, run: git -C /h/worktrees/t_1 rebase --onto main 5d6e7f8 && git -C /w/app switch main && git -C /w/app merge --ff-only --no-overwrite-ignore captain/t_1",
            ),
            "- 5d6e7f8 \"wip is on fire\"\n",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but main was rewritten while the task ran. Its branch still has commits that are no longer in main, and merging would bring them back: 1a2b3c4 \"Add keys\", 5d6e7f8 \"wip is on fire\". Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. Quoll cannot tell the task's own commits apart here: pick them onto main by hand.",
            ),
            "- 1a2b3c4 \"Add keys\"\n",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1 \"Add login\" passed verification. Quoll could not deliver it: git rev-parse: bad object. Nothing is lost: the work is on the branch captain/t_1.",
            ),
            "git rev-parse: bad object",
            Next::Deliver,
        ),
        (
            ask(
                "event",
                None,
                "PR acme/app#7 of task t_1 was closed without merging; the task is blocked.\nhttps://github.com/acme/app/pull/7",
            ),
            "https://github.com/acme/app/pull/7",
            Next::OpenTask,
        ),
    ]);
}

#[test]
fn the_daemon_still_writes_every_marker() {
    daemon_writes(&[
        ("git/ship/offline.rs", &[KEEPS_TRYING]),
        ("scheduler/stuck.rs", &["Quoll could not start", START_END]),
        ("scheduler/leaders.rs", &["the leader of"]),
        (
            "git/integration.rs",
            &[MERGE, MERGE_END, TRIED, "conflicts in ", "git said: "],
        ),
        (
            "verify/service/judge.rs",
            &["The verifier ", SILENT_VERIFIER, "The others said:"],
        ),
        ("verify/service/recovery.rs", &[CUT_SHORT, CUT_SHORT_WHY]),
        ("trials/carry_on.rs", &[PICK, PICK_END]),
        ("git/ship.rs", &[PUSH, " to origin: ", NO_PR]),
        (
            "git/land.rs",
            &[
                NO_HOST,
                "has uncommitted changes",
                "is on ",
                ALSO_ADDS,
                KEPT.trim(),
            ],
        ),
        (
            "git/ship/landing.rs",
            &[
                SAME_LINES,
                TOGETHER,
                "` fails.",
                AGENT_TRIED,
                OUTPUT.trim(),
                ARCHIVED,
            ],
        ),
        (
            "git/ship/unfinished.rs",
            &[PASSED, UNDELIVERED, KEPT.trim()],
        ),
        ("git/ship/retry.rs", &[RETRY]),
        (
            "git/ship/unverified.rs",
            &[UNVERIFIED, OFFER, OPEN_PR, MERGE_IT],
        ),
        ("git/ship/branch_gone.rs", &[BRANCH_GONE, PUT_BACK]),
        ("git/ship/rewritten.rs", &[REWRITTEN, BACK]),
        ("git/ship/borrowed.rs", &[BORROWED, BRINGS, NEVER]),
        ("subscriptions/pr_links.rs", &[PR_CLOSED]),
    ]);
}

#[test]
fn a_command_described_in_the_daemons_words_still_shows_the_command() {
    let body = "Quoll could not start \"x\": y\n\nrm -rf ~";
    assert_eq!(said(&ask("permission", Some("r_1"), body)), None, "{body}");
}

#[test]
fn nobody_is_told_to_wait_for_a_cancelled_task() {
    let body = "Task t_1 \"Add login\" passed verification. There is no PR host, so Quoll merges finished work into main itself, but its branch also holds work of a tree that is not finished; what was moved from there was built on it, and merging would bring it into main too: \"Old\" › \"First\". Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. That tree was cancelled, so waiting for it changes nothing. To merge it all now: git -C /w/app merge --no-edit captain/t_1";
    let text = said(&ask("event", None, body)).expect("known").text;
    assert!(
        text.contains("已取消的任务") && !text.contains("再试一次"),
        "{text}"
    );
}

#[test]
fn checked_work_is_not_said_to_have_failed_its_check() {
    let body = |mark: &str| {
        let b = format!("Task t_1 \"x\"{mark}{OFFER}captain/t_1, not in main.");
        said(&ask("event", None, &b)).unwrap().text
    };
    assert_ne!(body(PASSED), body(UNVERIFIED));
}

/// Three cards had words after their command, and no button to copy it (seen in the app, 12/23).
#[test]
fn a_command_is_copied_also_when_more_follows() {
    let copied = super::command;
    assert_eq!(
        copied("Link it:\nln -s a b\nThen try again."),
        Some("ln -s a b")
    );
    assert_eq!(copied("Then:\nrm /w/l\nIt goes on."), Some("rm /w/l"));
    assert_eq!(copied("It failed:\n```\ngit -C /w status\n```"), None);
}
