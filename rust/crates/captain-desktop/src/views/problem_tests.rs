use captain_protocol::{CaptainError, ErrorCode};

use super::{in_text, known, reason, was_offline};
use crate::ui::language::set_for_this_thread;

fn has_han(s: &str) -> bool {
    s.chars().any(|c| ('\u{4e00}'..='\u{9fff}').contains(&c))
}

/// One refusal a line: the file that writes it (under `rust/crates`), the words it is known by,
/// and a whole message.
const WRITTEN: &str = r#"
core:domains/runs/one_worker.rs | already has a | t_1 already has a worker running (r_01a2)
core:domains/runs/one_worker.rs | already has a | t_1 already has a leader running (r_01a2)
daemon:domains/runs/service/follow_up.rs | has ended and | run r_01a2 has ended and t_1 already has a worker running (r_01b3)
core:domains/runs.rs | has ended; nothing to take over | run r_01a2 has ended; nothing to take over
daemon:domains/runs/service/records.rs | has no live terminal | run r_01a2 has no live terminal
daemon:domains/runs/service/start.rs | has no session to resume | run r_01a2 has no session to resume
daemon:domains/verify/service/progress.rs | is already being verified | task t_1 is already being verified
core:domains/asks.rs | is already | ask a_1 is already answered
daemon:domains/asks.rs | no longer waiting for a decision on | the agent is no longer waiting for a decision on a_1
daemon:domains/captain/service.rs | Quoll is open in a terminal | Quoll is open in a terminal
daemon:domains/captain/service/launch.rs | Claude has not been trusted in | Claude has not been trusted in /x
daemon:domains/captain/service/recall.rs | waits for you to trust its folder | Quoll has not started: it waits for you to trust its folder
daemon:domains/captain/service/recall.rs | has not reached Quoll yet | this message has not reached Quoll yet: try again
daemon:domains/captain/service/recall.rs | already answered this message | Quoll has already answered this message
daemon:domains/captain/service/recall.rs | there is no message to take back | there is no message to take back
daemon:domains/captain/service/recall.rs | is not working on this message now | Quoll is not working on this message now
daemon:domains/captain/service/recall.rs | there is nothing to take back | Quoll is not running: there is nothing to take back
daemon:domains/runs/service/recall.rs | there is a newer message | there is a newer message: take that one back first
daemon:domains/runs/service/recall.rs | turn ended before it could be stopped | Quoll's turn ended before it could be stopped
daemon:domains/runs/service/recall.rs | terminal has a question open or text typed in it | Quoll's terminal has a question open or text typed in it
core:domains/tasks/commands.rs | this dependency would create a cycle | this dependency would create a cycle
core:domains/tasks/commands/checks.rs | would deadlock with the task tree | this move would deadlock with the task tree: t_1 could never start
core:domains/tasks/commands.rs | a task cannot block itself | a task cannot block itself
core:domains/tasks/commands.rs | cannot move under itself or its descendant | a task cannot move under itself or its descendant
core:domains/tasks/commands/checks.rs | tree already has worktrees in its repository | --repo: t_1's tree already has worktrees in its repository
daemon:domains/git/worktrees.rs | tree works in no repository | task t_1's tree works in no repository
daemon:domains/plans/check.rs | a plan check of | a plan check of t_1 is already running (r_01a2)
daemon:domains/tasks.rs | a plan check of | plan.approve: a plan check of this tree is still running; its findings would land on a plan already running
daemon:domains/code_comments.rs | is paused: no agent would read the comments | task t_1 is paused: no agent would read the comments
daemon:domains/plans/check.rs | has no subtasks to check | task t_1 has no subtasks to check
daemon:domains/plans/reviews.rs | no draft plan to review under | no draft plan to review under t_1: its tree has no live draft task, or a leader runs it
core:domains/comments.rs | a comment needs a body | a comment needs a body
core:domains/comments.rs | appears more than once in the | "x" appears more than once in the brief
core:domains/comments.rs | is not in the task's | "x" is not in the task's brief
daemon:domains/trials/start.rs | has subtasks | task t_1 has subtasks: trials run on leaf tasks only
daemon:domains/trials/start.rs | has a live run ( | task t_1 has a live run (r_01a2): stop it before a trial
daemon:domains/trials/start.rs | already has trial | task t_1 already has trial e_1 (running): wait for it or stop it first
daemon:domains/trials/pick.rs | wait for it to finish | trial e_1 is running: wait for it to finish or stop it first
core:domains/trials.rs | is still running | trial e_1 is still running
core:domains/trials.rs | , not running | trial e_1 is done, not running
core:domains/trials.rs | never ran | variant 2 never ran
daemon:domains/trials/service.rs | cleaned up | variant 1's branch b_1 is gone (cleaned up 7 days after the pick)
daemon:domains/git/worktrees/trials.rs | a pick would replace | task t_1's own worktree has uncommitted changes (a.rs); a pick would replace it
daemon:domains/git/worktrees/trials.rs | before picking again | task t_1's worktree has uncommitted changes (a.rs); commit them before picking again
daemon:domains/browser/mod.rs | browsers are running already | 3 browsers are running already (t_1, t_2, t_3)
daemon:domains/code/service/browse.rs | has no files yet | task t_1 has no files yet
daemon:domains/code/service/browse.rs | has no worktree or branch yet | task t_1 has no worktree or branch yet
daemon:domains/code/paths.rs | no such file: | no such file: a.rs
daemon:domains/code/paths.rs | path leaves the worktree: | path leaves the worktree: a.rs
daemon:domains/runs/service/lifecycle.rs | is | run r_01a2 is exited
daemon:domains/runs/service/start.rs | was stopped before it started | run r_01a2 was stopped before it started
core:domains/tasks/commands.rs | is not a sibling at the target position | t_1 is not a sibling at the target position
core:domains/tasks/commands/checks.rs | run(s) in this subtree are still active | 2 run(s) in this subtree are still active
daemon:domains/trials/budget.rs | the daily trial budget is $ | the daily trial budget is $30.00; $0.00 spent in the last 24 hours leaves $30.00, less than this trial's $40.00
daemon:domains/trials/budget.rs | past trials on tasks of this size cost $ | past trials on tasks of this size cost $9.00 for these variants, more than its budget of $5.00
daemon:domains/trials/budget.rs | your settings can't be used: | your settings can't be used: config.json is not JSON: trailing comma at line 1 column 33
daemon:domains/code/service/browse.rs | search failed: | search failed: timed out
daemon:domains/code/service/browse.rs | is not a file | libs/sub is not a file
daemon:domains/code/service/changes.rs | is not in this diff | a.rs is not in this diff
core:domains/wiki/commands.rs | is taken | slug "x" is taken
daemon:server/connection.rs | is too large to send | the answer to task.report is too large to send: frame of 17000000 bytes exceeds 16777216
core:domains/tasks/commands.rs | is at version | task t_1 is at version 5, not 4
core:domains/comments.rs | is archived | task t_1 is archived
daemon:domains/git/worktrees/repos.rs | has no repository to run in | "x" (t_1) has no repository to run in: /x is not a git repository
daemon:domains/git/worktrees/repos.rs | does not exist | "x" (t_1) has no repository to run in: /x does not exist
daemon:domains/git/worktrees/repos.rs | the workspace | the workspace /x does not exist
daemon:domains/git/worktrees/repos.rs | is not a git repository | workspace /x is not a git repository
daemon:domains/git/worktrees/closed.rs | Quoll may not read | Quoll may not read /x
daemon:domains/git/worktrees/repos.rs | is in Quoll's home, not a repository | /x is in Quoll's home, not a repository to work in
daemon:domains/git/worktrees/repos.rs | has no commit on its default branch | /x has no commit on its default branch to start a worktree from
daemon:domains/git/worktrees.rs | exists but is not a worktree of this repository | /x exists but is not a worktree of this repository
daemon:domains/git/cmd.rs | is not there | git worktree prune failed (127): the folder /x is not there
daemon:domains/tasks/input.rs | there is no model " | there is no model "sonet"; did you mean sonnet?
daemon:domains/tasks/input.rs | there is no effort " | there is no effort "banana"
daemon:domains/tasks/input.rs | a model is one word | a model is one word, its name alone
daemon:domains/tasks/input.rs | a task needs a title | a task needs a title
daemon:domains/tasks/input.rs | too long to start an agent with | the brief and acceptance criteria are too long to start an agent with: 2000 KB, at most 100 KB
daemon:dispatch.rs | safe mode | daemon is in safe mode after repeated crashes: it starts no runs
daemon:domains/connectors/sign_in.rs | paste the whole address | paste the whole address, ending in /oauth/callback?…
daemon:domains/connectors/sign_in.rs | No code in the reply | No code in the reply.
daemon:domains/connectors/sign_in.rs | This sign-in link | This sign-in link for jira expired. Start again in Quoll.
daemon:domains/connectors/sign_in.rs | daemon web port | connectors need the daemon web port for the sign-in redirect
"#;

#[test]
fn a_known_reason_reads_in_the_apps_language_without_ids() {
    let crates = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    for line in WRITTEN.trim().lines() {
        let mut cells = line.split(" | ");
        let mut cell = || cells.next().unwrap_or_default();
        let (file, words, message) = (cell(), cell(), cell());
        let path = format!("captain-{}", file.replace(':', "/src/"));
        let src = std::fs::read_to_string(crates.join(path)).unwrap_or_default();
        // Reworded there, its raw English would be back on the page.
        assert!(
            src.replace("\\\"", "\"").contains(words),
            "{file} no longer writes {words:?}"
        );
        assert!(message.contains(words), "{message}");
        for english in [false, true] {
            set_for_this_thread(Some(english));
            let said = known(&CaptainError::new(ErrorCode::Conflict, message));
            set_for_this_thread(None);
            let said = said.unwrap_or_else(|| panic!("no words for {message}"));
            assert_eq!(has_han(&said), !english, "{said}");
            for bad in ["t_1", "r_01", "a_1", "e_1", "worktree", "version 5"] {
                assert!(!said.contains(bad), "{bad} in {said}");
            }
        }
    }
}

/// Cards of real runs showed these in English, one with "fix it on the task page" for a full disk.
#[test]
fn a_reason_inside_a_card_has_words_too() {
    let says = |m: &str| in_text(m).unwrap_or_default();
    for full in [
        "mkdir /h/runs/r_1: No space left on device (os error 28)",
        "database or disk is full",
        "git worktree add -b x /h/worktrees/t_1 failed (128): fatal: could not write to '/h/worktrees/t_1/.git': No space left on device",
    ] {
        assert_eq!(says(full), "磁盘满了");
    }
    assert_eq!(
        says(
            "your settings can't be used: config.json: \"verify\" is wrong, unknown field `comands` (correct the file in Quoll's folder, then try again)"
        ),
        "Quoll 文件夹里的 config.json 写错了，改好再试（\"verify\" is wrong, unknown field `comands`）"
    );
    assert_eq!(says("disk I/O error"), "磁盘读写出错");
    assert_eq!(says("the daemon is stopping"), "Quoll 当时正在关闭");
    assert_eq!(
        says("run r_1 was stopped before it started"),
        "它还没启动就被停掉了"
    );
}

#[test]
fn the_exact_reason_wins_over_the_general_one() {
    let not_found = |m: &str| reason(&CaptainError::new(ErrorCode::NotFound, m));
    assert_eq!(not_found("no task t_1"), "找不到了，可能已经被删除");
    assert_eq!(not_found("no such file: a.rs"), "文件已经不在了");
    let link = CaptainError::new(ErrorCode::Forbidden, "path leaves the worktree: a.rs");
    assert!(reason(&link).starts_with("这是个链接"));
    assert!(not_found("libs/sub is not a file").starts_with("这是一个文件夹"));
    let conflict = |m: &str| reason(&CaptainError::new(ErrorCode::Conflict, m));
    assert_eq!(
        conflict("task t_1 has no subtasks to check"),
        "还没有子任务，没什么可检查的"
    );
}

#[test]
fn an_unknown_reason_stays_as_the_daemon_wrote_it() {
    let e = CaptainError::new(ErrorCode::Validation, "something new");
    assert_eq!(known(&e), None);
    assert_eq!(reason(&e), "something new");
    let e = CaptainError::new(ErrorCode::Internal, "disk full");
    assert_eq!(reason(&e), "Quoll 内部出错：disk full");
}

#[test]
fn a_database_that_cannot_be_written_is_said_in_plain_words() {
    let of = |m: &str| reason(&CaptainError::new(ErrorCode::Internal, m));
    assert_eq!(
        of("database or disk is full"),
        "磁盘满了，存不下；清出一些空间再试"
    );
    assert_eq!(
        of("database is locked"),
        "别的程序正占着 Quoll 的数据库；关掉它再试"
    );
    for m in [
        "spawn node: Resource temporarily unavailable (os error 35)",
        "spawn claude: Too many open files (os error 24)",
        "git worktree prune failed (127): Too many open files (os error 24)",
    ] {
        assert_eq!(of(m), "这台电脑上开着的程序太多，起不了新的；关掉一些再试");
    }
}

#[test]
fn a_git_failure_says_what_git_said_not_its_command() {
    let of = |m: &str| reason(&CaptainError::new(ErrorCode::Internal, m));
    let add = "git worktree add --quiet /h/worktrees/t_1 task/t_1 failed (128): Preparing worktree\nfatal: 'task/t_1' is already checked out at '/x'";
    assert_eq!(
        of(add),
        "git 出错：'task/t_1' is already checked out at '/x'"
    );
    assert_eq!(of("git merge x failed (1): odd"), "git 出错：odd");
    let none = "git merge x failed (1): ";
    assert_eq!(of(none), format!("Quoll 内部出错：{none}"));
}

#[test]
fn only_the_not_connected_notice_goes_with_the_reconnect() {
    let offline = CaptainError::new(ErrorCode::DaemonUnavailable, "captaind is not running");
    let other = CaptainError::new(ErrorCode::Validation, "something new");
    for english in [false, true] {
        set_for_this_thread(Some(english));
        assert!(was_offline(&crate::views::failed("x", &offline)));
        assert!(!was_offline(&crate::views::failed("x", &other)));
    }
    set_for_this_thread(None);
}

#[test]
fn a_closed_web_port_is_not_a_daemon_that_is_away() {
    let e = CaptainError::new(
        ErrorCode::DaemonUnavailable,
        "connectors need the daemon web port for the sign-in redirect",
    );
    assert!(reason(&e).contains("网页端口"));
    assert!(!was_offline(&crate::views::failed("x", &e)));
}

#[test]
fn a_missing_claude_is_not_an_internal_error() {
    let e = CaptainError::new(
        ErrorCode::Internal,
        "claude is not installed, or not on the daemon's PATH (`capi doctor` checks)",
    );
    assert!(reason(&e).starts_with("没找到 claude：先装 Claude Code"));
}

#[test]
fn a_deleted_task_folder_comes_back_on_a_retry() {
    let said = in_text("/h/worktrees/t_1 does not exist").unwrap();
    assert!(said.contains("重新建一个"), "{said}");
    let said = in_text("/w/app does not exist").unwrap();
    assert!(said.contains("放回原处"), "{said}");
}

#[test]
fn an_agent_that_has_ended_is_named_without_its_id() {
    let said = in_text("run r_01a2 is exited").unwrap();
    assert_eq!(said, "它的程序已经退出了");
}

#[test]
fn a_stacked_pr_names_the_one_to_merge_first() {
    let e = CaptainError::new(ErrorCode::Conflict, "a builds on b")
        .with_data(serde_json::json!({"mergeFirst": "https://github.com/acme/app/pull/7"}));
    assert!(known(&e).unwrap().ends_with("先合并 #7"));
}
