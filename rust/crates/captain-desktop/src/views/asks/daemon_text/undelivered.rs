//! Finished work Captain holds back until the person has done something, whichever way it goes out.

use super::standing::left_out;
use super::{Next, Said, between, reason, some};
use crate::{t, tf};

const HELD_BACK: &str = "Not merged or pushed: ";
const SUBMODULE: &str = "commits in a submodule that are not pushed (";
const GOES_ON: &str = " and Captain goes on by itself: ";
const ELSEWHERE: &str = "It is not delivered: ";
const ELSEWHERE_END: &str = " Put that work on the task's branch";
const PR_BELOW: &str = "The PR below ";
const NO_DEFAULT: &str = " has no main or master, and more than one other branch";
const NAME_IT: &str = "Name it with `";
const NOT_POINTED: &str = " was merged, but gh could not point this one at ";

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
                "任务做完了，但子模块 {paths} 里有提交还没推送，别人拿不到完整的代码，所以没有合入。\n把它们推上去，Captain 会自己接着交付：\n{push}",
                "The work is done, but the submodule {paths} has commits that are not pushed, so nobody else could check it out, and it is not merged.\nPush them, and Captain goes on by itself:\n{push}"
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
                "任务做完了，但仓库里没有 main 或 master，别的分支又不止一个，Captain 不知道该合到哪个，所以没有合入。代码还在任务的分支上。\n告诉它主分支叫什么，再点「再试一次」：\n{name}",
                "The work is done, but the repository has no main or master and more than one other branch, so Captain cannot tell where to merge it. It is still on the task's branch.\nName the main branch, then click “Try again”:\n{name}"
            ),
            Next::Deliver,
        );
    }
    let (_, to) = rest.strip_prefix(PR_BELOW)?.split_once(NOT_POINTED)?;
    let (base, why) = to.split_once(": ")?;
    let why = reason(why);
    some(
        t!("PR 要改目标分支", "PR needs a new base"),
        tf!(
            "它下面的 PR 已经合并，但 Captain 没能把这个任务的 PR 改到 {base}：{why}。\n到 GitHub 上把 PR 的目标分支改成 {base}。",
            "The PR below it was merged, but Captain could not point this task's PR at {base}: {why}.\nChange the PR's base branch to {base} on GitHub."
        ),
        Next::OpenTask,
    )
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
                    "Not merged or pushed yet: captain/t_1 points at commits in a submodule that are not pushed (libs/a, libs/b). Nobody else could check it out. Nothing is lost. Push them, to this branch or one of your own, and Captain goes on by itself: git -C /w/a push origin 1a2b:refs/heads/captain/t_1 && git -C /w/b push origin 3c4d:refs/heads/captain/t_1",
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
                    "Captain could not deliver it: /w/a has no main or master, and more than one other branch, so Captain can't tell which one finished work goes into. Name it with `git -C /w/a config init.defaultBranch <branch>`, then try again. Nothing is lost: the work is on the branch captain/t_1.",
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
        ]);
    }
}
