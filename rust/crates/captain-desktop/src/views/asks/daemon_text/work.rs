//! Tasks that could not start, be checked, merge or be delivered.

use super::{Next, Said, between, reason, some};
use crate::{t, tf};

const START: &str = "Captain could not start ";
const START_END: &str = " Fix it and change the task (or start it by hand)";
const LEADER_OF: &str = "the leader of ";
const MERGE: &str = " does not merge into ";
const MERGE_END: &str = " Tasks cut from ";
const TRIED: &str = " A worker already tried to resolve it ";
const SILENT_VERIFIER: &str = " stopped without a verdict.";
const OTHERS: &str = "The others said:\n";
const CUT_SHORT: &str = " was cut short by a daemon restart";
const CUT_SHORT_WHY: &str = " and could not be finished or started again (";
const PICK: &str = " did not carry on from it: ";
const PICK_END: &str = " Its branch holds the picked work";
const PASSED: &str = " passed verification. ";
const PUSH: &str = "Could not push ";
const NO_PR: &str = ", but gh could not open a PR: ";
const NO_HOST: &str = "There is no PR host, so Captain ";
const PR_CLOSED: &str = " was closed without merging; the task is blocked.";

pub(super) fn work(b: &str) -> Option<Said> {
    if let Some(rest) = b.strip_prefix(START) {
        let why = rest.split_once("\": ")?.1;
        let why = why.split_once(START_END).map_or(why, |(w, _)| w);
        // The hint is a `capi` command for an agent; the page's own controls do the same.
        let why = reason(why.split_once(" Fix: ").map_or(why, |(w, _)| w));
        return some(
            t!("启动不了", "Couldn't start"),
            tf!(
                "原因：{why}。\n在任务页改好，再点「重试」。",
                "Why: {why}.\nFix it on the task page, then click “Try again”."
            ),
            Next::Start {
                leader: rest.starts_with(LEADER_OF),
            },
        );
    }
    if b.starts_with("The verifier ") && b.contains(SILENT_VERIFIER) {
        let others = b
            .split_once(OTHERS)
            .map(|(_, o)| tf!("\n其他验收者说：\n{o}", "\nThe other verifiers said:\n{o}"))
            .unwrap_or_default();
        return some(
            t!("验收没有结论", "No verdict"),
            tf!(
                "验收者没给结论就停了，任务还没验过。{others}",
                "The verifier stopped without a verdict, so the task is not checked yet.{others}"
            ),
            Next::Verify,
        );
    }
    if b.starts_with("Verification of ") && b.contains(CUT_SHORT) {
        let why = between(b, CUT_SHORT_WHY, "). Verify it again").map_or_else(String::new, reason);
        return some(
            t!("验收没有结论", "No verdict"),
            tf!(
                "Captain 重启打断了验收，没能接着验：{why}。",
                "A Captain restart cut the check short and it could not go on: {why}."
            ),
            Next::Verify,
        );
    }
    if b.starts_with('"') && b.contains(MERGE) {
        return merge(b);
    }
    if b.starts_with("Trial ") && b.contains(PICK) {
        let why = reason(between(b, PICK, PICK_END)?);
        return some(
            t!("评测结果没接上", "Pick not applied"),
            tf!(
                "你选的那份评测结果已经在任务的分支上，但任务没能接着走：{why}。\n在任务页看一眼，标为完成或重新选。",
                "The eval result you picked is on the task's branch, but the task did not go on: {why}.\nLook at the task page and mark it done, or pick again."
            ),
            Next::OpenTask,
        );
    }
    if b.starts_with("Task ") && b.contains(PASSED) {
        return delivery(b.split_once(PASSED)?.1);
    }
    if b.starts_with("PR ") && b.contains(PR_CLOSED) {
        let url = b.lines().nth(1).unwrap_or_default();
        return some(
            t!("PR 被关了", "PR closed"),
            tf!(
                "这个任务的 PR 没合并就被关了，任务停在这里。\n{url}",
                "This task's PR was closed without merging, so the task is on hold.\n{url}"
            ),
            Next::OpenTask,
        );
    }
    None
}

fn merge(b: &str) -> Option<Said> {
    let what = b.split_once("): ")?.1;
    let what = what.split_once(MERGE_END).map_or(what, |(w, _)| w);
    let (what, tried) = match what.split_once(TRIED) {
        Some((w, n)) => (w, n.split(' ').next().unwrap_or_default()),
        None => (what, ""),
    };
    let files = what.trim().trim_end_matches('.');
    let why = match files.strip_prefix("conflicts in ") {
        Some(list) => list
            .split(", ")
            .map(|f| format!("- {f}"))
            .collect::<Vec<_>>()
            .join("\n"),
        None => reason(files.trim_start_matches("git said: ")),
    };
    let tried = if tried.is_empty() {
        String::new()
    } else {
        tf!(
            "\nagent 已经试着解决过 {tried} 次。",
            "\nTries by an agent so far: {tried}."
        )
    };
    some(
        t!("合并冲突", "Merge conflict"),
        tf!(
            "做完了，但合不进上一级任务的代码：\n{why}{tried}\n重新打开任务，写清楚保留哪边，agent 会接着解决。",
            "Done, but it does not merge into the parent task's code:\n{why}{tried}\nReopen the task and say which side to keep; an agent takes it from there."
        ),
        Next::OpenTask,
    )
}

/// The tree is done, by a pass or by the person accepting it, but its work did not leave Captain.
fn delivery(rest: &str) -> Option<Said> {
    let text = if rest.starts_with(PUSH) {
        let why = reason(rest.split_once(" to origin: ")?.1);
        tf!(
            "任务做完了，但代码没能推到 GitHub：{why}。",
            "The work is done, but the code could not be pushed to GitHub: {why}."
        )
    } else if let Some((_, why)) = rest.split_once(NO_PR) {
        let why = reason(why);
        tf!(
            "任务做完了，代码也推上去了，但 PR 没开成：{why}。",
            "The work is done and the code is pushed, but the PR could not be opened: {why}."
        )
    } else {
        let why = rest.strip_prefix(NO_HOST)?;
        // The command that lands it by hand is worth keeping: it is the one way left.
        let by_hand = why
            .split_once("git -C ")
            .map(|(_, c)| format!("\ngit -C {c}"))
            .unwrap_or_default();
        if why.contains("has uncommitted changes") {
            tf!(
                "任务做完了，但仓库里有没提交的改动，Captain 没敢合并。先提交或 stash，再运行：{by_hand}",
                "The work is done, but the repository has uncommitted changes, so Captain did not merge it. Commit or stash them, then run:{by_hand}"
            )
        } else if why.contains("is on ") {
            tf!(
                "任务做完了，但仓库现在不在主分支上，Captain 没有合并。可以自己运行：{by_hand}",
                "The work is done, but the repository is not on its main branch, so Captain did not merge it. To merge it yourself, run:{by_hand}"
            )
        } else {
            t!(
                "任务做完了，但主分支在这期间往前走了，不能直接合并。需要你自己把任务的分支合进去。",
                "The work is done, but the main branch has moved on since, so it cannot be merged directly. Merge the task's branch yourself."
            )
            .to_owned()
        }
    };
    some(t!("没能交付", "Not delivered"), text, Next::OpenTask)
}

#[cfg(test)]
#[path = "work_tests.rs"]
mod tests;
