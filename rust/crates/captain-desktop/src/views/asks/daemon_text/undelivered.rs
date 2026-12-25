//! Finished work Captain holds back until the person has done something, whichever way it goes out.

use super::standing::left_out;
use super::work::bullets;
use super::{Next, Said, between, reason, some};
use crate::{t, tf};

const HELD_BACK: &str = "Not merged or pushed: ";
const SUBMODULE: &str = "commits in a submodule that are not pushed (";
const GOES_ON: &str = " and Quoll goes on by itself: ";
const ELSEWHERE: &str = "It is not delivered: ";
const ELSEWHERE_END: &str = " Put that work on the task's branch";
const PR_BELOW: &str = "The PR below ";
const NO_DEFAULT: &str = " has no main or master, and more than one other branch";
const NAME_IT: &str = "Name it with `";
const NOT_POINTED: &str = " was merged, but gh could not point this one at ";
const REMOTES: &str = "This repository has several remotes (";
const REMOTES_END: &str = ") and none is called origin";
const SAY_WHICH: &str = "Say which one: ";
const THEN_AGAIN: &str = ", then try again. Or merge it";
const BARE: &str = " is a bare repository and none of its worktrees is on ";
const TO_MOVE: &str = " to it: ";
const NO_CONFLICT: &str =
    "and named no conflict. Files left uncommitted in the task's own directory";
const TO_MERGE: &str = " To merge it: ";
const MERGED_INTO: &str = " was merged into ";
const BEFORE: &str = ", whose own PR was merged before, so its work is not on ";
const ANOTHER: &str = ". It needs another PR.";
const CLOSED: &str = ", whose own PR was closed, so its work is not on ";
const REOPEN: &str = ". To bring both there, reopen that PR and merge it: ";

pub(super) fn undelivered(rest: &str) -> Option<Said> {
    let label = t!("没能交付", "Not delivered");
    if rest.starts_with(HELD_BACK) {
        let names = left_out(rest)?;
        return some(
            label,
            tf!(
                "这些子任务显示已完成，但它们的代码不在这个任务里，所以没有合入，也没有推送：\n{names}\n代码没丢。重新打开子任务，让 agent 把代码合进来，再点「再试一次」。不要的话，就取消那个子任务。",
                "These subtasks show as done, but their code is not in this task, so it was neither merged nor pushed:\n{names}\nNothing is lost. Reopen the subtask and have its agent merge the code, then click “Try again”. If you do not want it, cancel that subtask."
            ),
            Next::Deliver,
        );
    }
    if let Some(paths) = between(rest, SUBMODULE, "). ") {
        let push = rest.split_once(GOES_ON)?.1.trim();
        return some(
            label,
            tf!(
                "任务做完了，但子模块 {paths} 里有提交还没推送，别人拿不到完整的代码，所以没有合入。\n把它们推上去，Quoll 会自己接着交付：\n{push}",
                "The work is done, but the submodule {paths} has commits that are not pushed, so nobody else could check it out, and it is not merged.\nPush them, and Quoll goes on by itself:\n{push}"
            ),
            Next::OpenTask,
        );
    }
    if rest.starts_with(ELSEWHERE) {
        let why = reason(between(rest, ELSEWHERE, ELSEWHERE_END)?);
        let why = super::stray(&why).unwrap_or(why);
        let why = why.trim_end_matches(['。', '.']);
        return some(
            label,
            tf!(
                "任务做完了，但有些代码不在任务的分支上，所以没有交付：{why}。\n把那些代码放到任务的分支上，再点「重新验收」。",
                "The work is done, but some of it is not on the task's branch, so it is not delivered: {why}.\nPut it on the task's branch, then click “Verify again”."
            ),
            Next::Verify,
        );
    }
    if rest.contains(NO_DEFAULT) {
        let name = between(rest, NAME_IT, "`")?;
        return some(
            label,
            tf!(
                "任务做完了，但仓库里没有 main 或 master，别的分支又不止一个，Quoll 不知道该合到哪个，所以没有合入。代码还在任务的分支上。\n告诉它主分支叫什么，再点「再试一次」：\n{name}",
                "The work is done, but the repository has no main or master and more than one other branch, so Quoll cannot tell where to merge it. It is still on the task's branch.\nName the main branch, then click “Try again”:\n{name}"
            ),
            Next::Deliver,
        );
    }
    if let Some(said) = elsewhere(rest) {
        return Some(said);
    }
    let (_, to) = rest.strip_prefix(PR_BELOW)?.split_once(NOT_POINTED)?;
    let (base, why) = to.split_once(": ")?;
    let why = reason(why);
    some(
        t!("PR 要改目标分支", "PR needs a new base"),
        tf!(
            "它下面的 PR 已经合并，但 Quoll 没能把这个任务的 PR 改到 {base}：{why}。\n到 GitHub 上把 PR 的目标分支改成 {base}。",
            "The PR below it was merged, but Quoll could not point this task's PR at {base}: {why}.\nChange the PR's base branch to {base} on GitHub."
        ),
        Next::OpenTask,
    )
}

/// Delivery that stops at how the repository is set up, or at the PR it went into.
fn elsewhere(rest: &str) -> Option<Said> {
    let mut next = Next::Deliver;
    let text = if rest.starts_with(REMOTES) {
        let names = bullets(between(rest, REMOTES, REMOTES_END)?);
        let config = between(rest, SAY_WHICH, THEN_AGAIN)?;
        tf!(
            "任务做完了，但仓库有几个远程，没有一个叫 origin，Quoll 不知道该推到哪个、在哪里开 PR：\n{names}\n选一个，把名字填进去运行，再点「再试一次」：\n{config}",
            "The work is done, but the repository has several remotes and none is called origin, so Quoll cannot tell where to push it and open the PR:\n{names}\nPut the name of one in this command and run it, then click “Try again”:\n{config}"
        )
    } else if rest.contains(BARE) {
        let base = between(rest, BARE, ". ")?;
        let by_hand = rest.rsplit_once(TO_MOVE)?.1.trim();
        // Before "is on another branch" in `work`, which told the person to switch back: there is
        // nothing to switch in a bare repository (exploratory test 12/23).
        tf!(
            "任务做完了，但这是一个 bare 仓库，也没有哪个 worktree 在 {base} 上，Quoll 没有地方合并。要把 {base} 移到任务的提交上，运行：\n{by_hand}",
            "The work is done, but this is a bare repository and none of its worktrees is on {base}, so Quoll has no place to merge it. To move {base} to the task's work, run:\n{by_hand}"
        )
    } else if rest.contains(NO_CONFLICT) {
        let by_hand = rest.rsplit_once(TO_MERGE)?.1.trim();
        tf!(
            "任务做完了，但 git 没能把它和先合入主分支的改动合到一起，也没说哪里冲突。多半是任务自己的文件夹里还有没提交的文件。先把它们提交，再点「再试一次」，或者自己合并：\n{by_hand}",
            "The work is done, but git could not combine it with what landed first, and named no conflict. Most likely the task's own folder still has uncommitted files. Commit them and click “Try again”, or merge it yourself:\n{by_hand}"
        )
    } else if rest.contains(CLOSED) {
        let (url, what) = rest.split_once(MERGED_INTO)?;
        let (into, what) = what.split_once(CLOSED)?;
        let (base, below) = what.split_once(REOPEN)?;
        next = Next::OpenTask;
        tf!(
            "它的 PR 合进了 {into}，但 {into} 自己的 PR 已经关掉了，所以这些代码不在 {base} 里。\n{url}\n要让两边都进 {base}，重新打开下面这个 PR 并合并：\n{below}\n只要这一个任务的代码，就告诉 Quoll。",
            "Its PR was merged into {into}, but the PR of {into} was closed, so this work is not in {base}.\n{url}\nTo bring both into {base}, reopen this PR and merge it:\n{below}\nIf you want only this task's work, tell Quoll."
        )
    } else {
        let (url, what) = rest.split_once(MERGED_INTO)?;
        let (into, base) = what.strip_suffix(ANOTHER)?.split_once(BEFORE)?;
        next = Next::OpenTask;
        tf!(
            "它的 PR 合进了 {into}，但 {into} 自己的 PR 在那之前就合并了，所以这些代码不在 {base} 里。要再开一个 PR。\n{url}",
            "Its PR was merged into {into}, but the PR of {into} had been merged before that, so this work is not in {base}. It needs another PR.\n{url}"
        )
    };
    some(t!("没能交付", "Not delivered"), text, next)
}

#[cfg(test)]
mod tests {
    use super::super::testkit::{ask, daemon_writes, reads_well};
    use super::*;

    #[test]
    fn work_held_back_reads_well() {
        let card = |text: &str| {
            let body = format!("Task t_1 \"Shop\" passed verification. {text}");
            ask("event", None, &body)
        };
        reads_well(vec![
            (
                card(
                    "Not merged or pushed: \"Shop\" would go out without finished work: \"Tax\" (branch captain/t_2) shows done, but its commits are not in captain/t_1. Nothing is lost, they are on the branch named. Either reopen it (`capi task set t_2 --intent todo --expect-version <v>`).",
                ),
                "- Tax\n",
                Next::Deliver,
            ),
            (
                card(
                    "Not merged or pushed yet: captain/t_1 points at commits in a submodule that are not pushed (libs/a, libs/b). Nobody else could check it out. Nothing is lost. Push them, to this branch or one of your own, and Quoll goes on by itself: git -C /w/a push origin 1a2b:refs/heads/captain/t_1 && git -C /w/b push origin 3c4d:refs/heads/captain/t_1",
                ),
                "\ngit -C /w/a push origin 1a2b:refs/heads/captain/t_1 && git -C /w/b push",
                Next::OpenTask,
            ),
            (
                card(
                    "It is not delivered: /w/t is on branch fix, not on captain/t_1, and has 2 commit(s) captain/t_1 lacks. Put that work on the task's branch, then set the task to verify again.",
                ),
                "fix",
                Next::Verify,
            ),
            (
                card(
                    "Quoll could not deliver it: /w/a has no main or master, and more than one other branch, so Quoll can't tell which one finished work goes into. Name it with `git -C /w/a config init.defaultBranch <branch>`, then try again. Nothing is lost: the work is on the branch captain/t_1.",
                ),
                "\ngit -C /w/a config init.defaultBranch <branch>",
                Next::Deliver,
            ),
            (
                card(
                    "The PR below https://github.com/o/r/pull/7 was merged, but gh could not point this one at main: HTTP 422\n",
                ),
                "HTTP 422",
                Next::OpenTask,
            ),
            (
                card(
                    "The branch quoll/x-1 was deleted before its work was delivered. If you know its last commit, put the branch back and try again. Otherwise reopen the task to have the work done again. To put it back: git -C /w/a branch quoll/x-1 <commit>",
                ),
                "\ngit -C /w/a branch quoll/x-1 <commit>\n",
                Next::Deliver,
            ),
            (
                card(
                    "This repository has several remotes (fork, upstream) and none is called origin, so Quoll does not know where to push the work and open its pull request. Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. Say which one: git -C /w/a config remote.pushDefault <name>, then try again. Or merge it into main without a pull request: git -C /w/a merge --no-edit captain/t_1",
                ),
                "- fork\n- upstream\n",
                Next::Deliver,
            ),
            (
                card(
                    "There is no PR host, so Quoll merges finished work into main itself, but /w/a.git is a bare repository and none of its worktrees is on main. Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. To move main to it: git -C /w/a.git fetch . captain/t_1:main",
                ),
                "\ngit -C /w/a.git fetch . captain/t_1:main",
                Next::Deliver,
            ),
            (
                card(
                    "There is no PR host, so Quoll merges finished work into main itself, but git could not combine it with the other work that landed there first, and named no conflict. Files left uncommitted in the task's own directory are the usual cause. Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main. To merge it: git -C /w/a merge --no-edit captain/t_1",
                ),
                "\ngit -C /w/a merge --no-edit captain/t_1",
                Next::Deliver,
            ),
            (
                card(
                    "https://github.com/o/r/pull/8 was merged into captain/t_9, whose own PR was merged before, so its work is not on main. It needs another PR.",
                ),
                "\nhttps://github.com/o/r/pull/8",
                Next::OpenTask,
            ),
            (
                card(
                    "https://github.com/o/r/pull/8 was merged into captain/t_9, whose own PR was closed, so its work is not on main. To bring both there, reopen that PR and merge it: https://github.com/o/r/pull/7",
                ),
                "\nhttps://github.com/o/r/pull/7\n",
                Next::OpenTask,
            ),
        ]);
    }

    #[test]
    fn the_daemon_still_writes_every_marker() {
        daemon_writes(&[
            (
                "git/ship/units.rs",
                &[HELD_BACK, ELSEWHERE, ELSEWHERE_END, NO_DEFAULT, NAME_IT],
            ),
            (
                "git/ship/submodules.rs",
                &[
                    "commits in a submodule that are not pushed",
                    " points at {UNPUSHED} (",
                    GOES_ON,
                ],
            ),
            ("git/ship/stack.rs", &[PR_BELOW, NOT_POINTED]),
            (
                "git/land.rs",
                &[REMOTES, REMOTES_END, SAY_WHICH, THEN_AGAIN, BARE, TO_MOVE],
            ),
            ("git/ship/landing.rs", &[NO_CONFLICT, TO_MERGE]),
            (
                "git/ship/missed.rs",
                &[MERGED_INTO, BEFORE, ANOTHER, CLOSED, REOPEN],
            ),
        ]);
    }
}
