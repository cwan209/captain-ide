use super::super::said;
use super::super::testkit::{ask, daemon_writes, reads_well};
use super::*;
use crate::ui::language::set_for_this_thread;

const START: Next = Next::Start { leader: false };

#[test]
fn a_task_that_stands_still_says_why_and_what_to_press() {
    let card = |why: &str, tail: &str| {
        let body = format!("Nothing is moving \"Add login\" (t_1): {why}{tail}");
        ask("stuck", None, &body)
    };
    reads_well(vec![
        (
            card(
                NOT_CHECKED,
                " Verify it (`capi task verify t_1`), or set it to done if you checked it yourself.",
            ),
            "",
            Next::Verify,
        ),
        (
            card(
                NOT_HANDED_OVER,
                " Verify it (`capi task verify t_1`).\nAlso standing still in this tree: \"Tax\", \"Cart\" and 3 more.",
            ),
            "\"Tax\", \"Cart\"",
            Next::Verify,
        ),
        (
            card(
                NOT_PASSED,
                " The check said: No test for the tax\nHave what is missing done, then verify it again (`capi task verify t_1`).",
            ),
            "No test for the tax",
            Next::Verify,
        ),
        (
            card(NOT_ADOPTED, " Verify it (`capi task verify t_1`)."),
            "",
            Next::Verify,
        ),
        (
            card(
                NOT_PICKED,
                " Pick one (`capi eval pick tr_1 --variant <n> --reason \"…\"`), or start an ordinary worker (`capi run start t_1`).",
            ),
            "",
            Next::OpenTask,
        ),
        (
            card(NONE_PASSED, " Pick one (`capi eval pick tr_1`)."),
            "",
            Next::OpenTask,
        ),
        (
            card(
                ONLY_DRAFTS,
                " Approve them on the plan page (or `capi plan approve <draft>`), or delete those no longer needed. Drafts: \"Docs\", \"Demo\".",
            ),
            "\"Docs\", \"Demo\"",
            Next::OpenPlan,
        ),
        (
            card(NOT_STARTED, " Start it (`capi run start t_1`)."),
            "",
            START,
        ),
        (
            card(
                ENDED,
                " Let it go on where it stopped (`capi run send r_01a`).",
            ),
            "",
            Next::Resume,
        ),
        (
            card(
                QUIET,
                " Tell the agent how to go on (`capi run send r_01a`).",
            ),
            "",
            Next::OpenTask,
        ),
        (
            card(
                BLOCKED,
                " Tell the agent how to go on (`capi run send r_01a`).",
            ),
            "",
            Next::OpenTask,
        ),
        (
            card(
                HELD_UP,
                " If what it waited for is settled, let it go on (`capi task set t_1 --intent todo`).",
            ),
            "",
            Next::Resume,
        ),
        (
            card(WAITING, " Look at its terminal (`capi run attach r_01a`)."),
            "",
            Next::Terminal,
        ),
    ]);
}

#[test]
fn what_captain_could_not_do_reads_well() {
    let left = "Not verified: \"Shop\" would go out without finished work: \"Tax\" (branch captain/t_2), \"Cart (new)\" (branch captain/t_3) shows done, but its commits are not in captain/t_1. Nothing is lost, they are on the branch named. Either reopen it (`capi task set t_2 --intent todo --expect-version <v>`) and have its worker merge captain/t_1.";
    reads_well(vec![
        (
            ask(
                "stuck",
                None,
                "Quoll could not merge the finished subtasks of \"Shop\" into its branch: disk full. It tries again when another subtask finishes and before the task is verified. Until then subtasks that start now lack that work. Once the cause is fixed, `capi task verify t_1` does both.",
            ),
            "disk full",
            Next::Verify,
        ),
        (
            ask(
                "stuck",
                None,
                "Quoll could not verify \"Shop\": no such model (capi config set verify.model <m>). Nobody is checking the task now. Once that is fixed, verify it again: `capi task verify t_1`. If you checked it yourself, set it to done.",
            ),
            "no such model",
            Next::Verify,
        ),
        (
            ask(
                "stuck",
                None,
                "Quoll could not finish the check of \"Shop\": disk full (os error 28). Nobody is checking the task now. Once that is fixed, verify it again: `capi task verify t_1`.",
            ),
            "disk full (os error 28)",
            Next::Verify,
        ),
        (
            ask(
                "stuck",
                None,
                "Quoll could not verify \"Shop\": git worktree prune failed (127): the folder /x/shop is not there. Nobody is checking the task now. Once that is fixed, verify it again: `capi task verify t_1`.",
            ),
            "/x/shop",
            Next::Verify,
        ),
        (
            ask("stuck", None, left),
            "- Tax\n- Cart (new)\n",
            Next::Verify,
        ),
        (
            ask(
                "event",
                None,
                "Task t_1: `a.rs`, `b.rs` and 2 more changed while the task was being verified. Quoll cannot tell whether you or the verifier did it, so it is checking the task again without the change and kept it on branch captain/kept-1. If it is yours: `git show captain/kept-1` shows it, `git cherry-pick captain/kept-1` brings it back.",
            ),
            "\ngit cherry-pick captain/kept-1",
            Next::OpenTask,
        ),
        (
            ask(
                "event",
                None,
                "\"Tax\" was moved under \"Shop\", which was already finished: it shows done there, but what \"Shop\" delivered does not have its work. That work is on branch captain/t_2. It goes out with the task it came from, if it was merged there and that task is finished; otherwise merge the branch by hand.",
            ),
            "captain/t_2",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                None,
                "\"Tax\" was merged, and the PR of \"Cart\" stacked on it does not merge into main: conflicts in a.rs, b.rs. Reopen it (`capi task set t_1 --intent todo --expect-version <v>`) and tell its worker to run `git fetch origin && git merge origin/main` and resolve it; Quoll updates the PR when it passes again.",
            ),
            "- a.rs\n- b.rs\n",
            Next::OpenTask,
        ),
        (
            ask(
                "stuck",
                None,
                "Sign in to the connector \"jira\" again. Its sign-in has expired or was revoked, so agents cannot use it. Sign in on the Connectors page or run `capi connector login jira`; this card closes by itself.",
            ),
            "jira",
            Next::Connectors,
        ),
    ]);
}

#[test]
fn work_an_older_captain_left_keeps_each_command_on_its_own_line() {
    let head = "An earlier Quoll stopped before it delivered finished work. These tasks passed verification, but their work is only on their own branches: not on the default branch, and in no pull request. To deliver one, run its command.";
    let merge = "\n\n- \"Tax\": git -C /w/app merge --no-edit captain/t_2";
    let push = "\n\n- \"Cart\": git -C /w/app push origin captain/t_3, then open a pull request from captain/t_3";
    let one = ask("event", None, &format!("{head}{push}"));
    reads_well(vec![
        (
            one.clone(),
            "\ngit -C /w/app push origin captain/t_3",
            Next::OpenTask,
        ),
        (
            ask("event", None, &format!("{head}{merge}{push}")),
            "\ngit -C /w/app merge --no-edit captain/t_2\n",
            Next::OpenTask,
        ),
    ]);
    let text = said(&one).unwrap().text;
    assert_eq!(
        super::super::command(&text),
        Some("git -C /w/app push origin captain/t_3")
    );
}

#[test]
fn an_agent_that_ended_at_its_start_says_what_captain_does_next() {
    let card = |on: &str, next: &str| {
        let body = format!(
            "Claude ended right after it started {on} (exit code 1), before it did anything.\nIts last words: error: unknown option\n{next}"
        );
        ask("stuck", None, &body)
    };
    let task = "on \"Add login (v2)\"";
    reads_well(vec![
        (
            card(
                task,
                "Agents on two tasks in a row ended like this. Quoll starts no other agent until one works; now and then it tries one again. Fix it (`capi doctor` checks Claude), then close this card to go on at once.",
            ),
            "error: unknown option",
            Next::GoOn,
        ),
        (
            card(
                task,
                "Quoll tries it again by itself, after longer and longer pauses; other tasks go on. `capi doctor` checks Claude.",
            ),
            "1",
            Next::OpenTask,
        ),
        (
            card(
                task,
                "Fix it (`capi doctor` checks Claude), then start the task again (`capi run start t_1`).",
            ),
            "error: unknown option",
            START,
        ),
        (
            card(task, &format!("Fix it.\n{TOO_OLD}")),
            "`claude update`",
            START,
        ),
        (
            card(
                FOR_CAPTAIN,
                "Fix it (`capi doctor` checks Claude), then send Quoll a message.",
            ),
            "error: unknown option",
            Next::OpenTask,
        ),
    ]);
    set_for_this_thread(Some(false));
    let silent = "Claude ended right after it started on \"X\" (signal 9), before it did anything.\nIt printed nothing.\nFix it";
    let text = said(&ask("stuck", None, silent)).unwrap().text;
    set_for_this_thread(None);
    assert!(
        text.contains("（信号 9）") && !text.contains("printed"),
        "{text}"
    );
}

#[test]
fn the_daemon_still_writes_every_marker() {
    daemon_writes(&[
        (
            "scheduler/watchdog.rs",
            &[
                "Nothing is moving \\\"",
                "\\nAlso standing still in this tree: ",
                NOT_CHECKED,
                NOT_HANDED_OVER,
                NOT_PASSED,
                CHECK_SAID,
                "\\nHave what is missing done, ",
                NOT_ADOPTED,
                NOT_PICKED,
                NONE_PASSED,
                NOT_STARTED,
                ENDED,
                NOT_PLANNED,
                QUIET,
                BLOCKED,
                HELD_UP,
                WAITING,
                ONLY_DRAFTS,
                DRAFTS,
                " and {more} more",
            ],
        ),
        (
            "verify/service/not_checked.rs",
            &[COULD_NOT, NOBODY_CHECKS, "{LEAD}{what} \\\"{}\\\": "],
        ),
        (
            "git/integration/not_merged.rs",
            &[
                "Quoll could not merge the finished subtasks of \\\"",
                "\\\" into its branch: ",
                AGAIN,
            ],
        ),
        ("verify/service/left_out.rs", &[LEFT_OUT]),
        (
            "git/worktrees/left_out.rs",
            &[WITHOUT, LACKS, "\\\"{}\\\" (branch {})"],
        ),
        ("verify/service/changed.rs", &[CHANGED, KEPT_IT, " more"]),
        (
            "git/moved.rs",
            &[MOVED, MOVED_BRANCH, "\\\" was moved under \\\""],
        ),
        ("git/ship/stack.rs", &[STACKED, REOPEN]),
        (
            "git/ship/unfinished.rs",
            &[UNDELIVERED, THEN_OPEN, "\\n\\n- \\\"{}\\\": {how}"],
        ),
        (
            "runs/service/early_exit.rs",
            &[DIED, FOR_CAPTAIN, LAST_WORDS, HELD, BY_ITSELF],
        ),
        (
            "connectors/sign_in_card.rs",
            &["Sign in to the connector \\\""],
        ),
    ]);
}

#[test]
fn an_agent_that_could_not_go_on_says_why() {
    let body = "Nothing is moving \"主任务\" (t_1): its agent ended without handing it over. It could not go on: the repository /r is not a git repository. Let it go on where it stopped (`capi run send r_1 --text \"…\"`), or verify it if the work is there (`capi task verify t_1`).\nAlso standing still in this tree: \"B\".";
    let said = standing(body).unwrap();
    assert_eq!(said.next, Next::Resume);
    assert_eq!(
        said.text,
        "刚才没能让 agent 接着做：the repository /r 不是 git 仓库。\n解决后再点「接着做」。\n同一棵任务树里也停着：\"B\"。"
    );
}

#[test]
fn a_merge_left_unfinished_in_the_tasks_folder_is_told_in_the_persons_language() {
    let state = "/w/t_1 is in the middle of a merge with conflicts in: a.rs, b.rs. Solve them and finish it (do not commit the conflict markers), or give it up with `git -C /w/t_1 merge --abort`, which drops what you solved so far";
    let body = format!(
        "Quoll could not merge the finished subtasks of \"Shop\" into its branch: {state}. It tries again when another subtask finishes and before the task is verified."
    );
    let said = standing(&body).unwrap();
    assert_eq!(said.next, Next::Verify);
    assert_eq!(
        said.text,
        "子任务做完了，但没能合到这个任务里：它的文件夹里有一次 merge 或 rebase 还没结束。\n文件夹：/w/t_1\n有冲突的文件：\n- a.rs\n- b.rs\n先把它做完，不要把冲突标记提交进去。不想要了就运行 `git -C /w/t_1 merge --abort`，但已经解决的部分也会丢掉。\n然后点「重新验收」，Quoll 会先合并再验收。"
    );
}

#[test]
fn a_leader_that_ended_before_its_plan_was_ready_can_go_on() {
    let body = "Nothing is moving \"主任务\" (t_1): its leader ended before its plan was ready. Let it go on where it stopped (`capi run send r_1 --text \"…\"`), or submit the plan as it is (`capi plan submit t_1`).";
    let said = standing(body).unwrap();
    assert_eq!(said.next, Next::Resume);
    assert_eq!(
        said.text,
        "负责人还没写完计划就退出了。点「接着做」，让它把计划写完。"
    );
}

/// Cards of real test runs, read one by one as the app shows them (12/24).
#[test]
fn a_card_names_the_reason_and_what_happens_next() {
    let text = |b: &str| said(&ask("stuck", None, b)).unwrap().text;
    let gone = text(
        "Claude ended right after it started for Quoll itself (exit code 1), before it did anything.\nIts last words: No conversation found with session ID: 01a2\nFix it (`capi doctor` checks Claude), then send Quoll a message.",
    );
    assert!(
        gone.contains("开一段新的") && !gone.contains("01a2"),
        "{gone}"
    );
    let full = text(
        "Quoll could not verify \"Shop\": database or disk is full. Nobody is checking the task now. Once that is fixed, verify it again: `capi task verify t_1`.",
    );
    assert_eq!(
        full,
        "验收没能进行：磁盘满了。现在没有人在验收这个任务。\n清出一些空间。\n解决后点「重新验收」。"
    );
    let many = text(
        "2 agents could not resume their sessions, so each started a fresh one from its task brief. Earlier conversations are not in their context:\n- \"A (b)\" (t_eee16cd7)\n- \"B\" (t_86ef66c4)",
    );
    assert!(many.ends_with("\n- \"A (b)\"\n- \"B\""), "{many}");
    let before_the_update = text(
        "Verification of t_1 was cut short by a daemon restart and could not be finished or started again (the daemon is stopping). Verify it again: `capi task verify t_1`.",
    );
    assert!(
        before_the_update.contains("Quoll 当时正在关闭"),
        "{before_the_update}"
    );
}
