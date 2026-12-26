//! Tasks that could not start, be checked, merge or be delivered.

use super::checkout::checkout;
use super::start::cause;
use super::theirs;
use super::undelivered::undelivered;
use super::unfinished::unfinished;
use super::{Next, Said, between, reason, some};
use crate::{t, tf};

const START: &str = "Quoll could not start ";
const START_END: &str = " Fix it and change the task (or start it by hand)";
const LEADER_OF: &str = "the leader of ";
const MERGE: &str = " does not merge into ";
/// Two subtasks with a PR each, and the upper of two stacked ones (`git/integration.rs`).
const OWN_PR: &str =
    ") has its own PR, and it conflicts with another finished subtask of this plan: ";
const OWN_PR_END: &str = " Whichever of the two PRs merges second";
const ON_PR: &str = ") is stacked on the PR of ";
const ON_PR_WHY: &str = ", which was changed since, and the two conflict: ";
const ON_PR_END: &str = " The order is settled: ";
const MERGE_END: &str = " Tasks cut from ";
const TRIED: &str = " A worker already tried to resolve it ";
const SILENT_VERIFIER: &str = " stopped without a verdict.";
/// Why, when it had got nowhere (the daemon's verify/service/progress.rs).
const LAST_COMMAND: &str = "; its last command was `";
const OTHERS: &str = "The others said:\n";
const CUT_SHORT: &str = " was cut short by a daemon restart";
const CUT_SHORT_OLD: &str = " and could not be finished or started again (";
const CUT_SHORT_WHY: &str = " and could not be finished or started again: ";
const PICK: &str = " did not carry on from it: ";
const PICK_END: &str = " Its branch holds the picked work";
const PICK_CUT: &str = "Quoll stopped while variant ";
const PICK_CUT_WHY: &str = "could not finish it now: ";
const PICK_CUT_END: &str = " Nothing was deleted.";
const PASSED: &str = " passed verification. ";
/// The person marked it done; no check passed.
const UNVERIFIED: &str = " was marked done without passing verification. ";
const OFFER: &str = "Its commits are only on the branch ";
/// Commits that came after the person was asked: the daemon asks again and names them.
const SINCE_ASKED: &str = " Added since you were asked: ";
/// Subtasks left unfinished when the person marked the tree done, and where their work is.
const LEFT_OPEN: &str = " Unfinished subtasks keep their commits on their own branches: ";
/// The answers that have the daemon deliver such work after all.
const OPEN_PR: &str = "Open the PR";
const MERGE_IT: &str = "Merge it";
const PUSH: &str = "Could not push ";
/// The last line of a card about a network that was away.
pub const KEEPS_TRYING: &str =
    "Quoll keeps trying by itself, and this card closes once the work is out.";
const NO_PR: &str = ", but gh could not open a PR: ";
const NO_HOST: &str = "There is no PR host, so Quoll ";
const UNDELIVERED: &str = "Quoll could not deliver it: ";
/// The answer that has the daemon deliver the work again.
pub const RETRY: &str = "Try again";
const ARCHIVED: &str = "the task was archived before its turn came";
const BRANCH_GONE: &str = " was deleted before its work was delivered.";
const PUT_BACK: &str = "To put it back: ";
const REWRITTEN: &str = " was rewritten while the task ran.";
const BACK: &str = "merging would bring them back: ";
const BORROWED: &str = "its branch also holds work of a tree that is not finished; ";
const BRINGS: &str = " too: ";
const NEVER: &str = "That tree was cancelled, so waiting for it changes nothing.";
const ALSO_ADDS: &str = "that this work also adds: ";
const SAME_LINES: &str = "that landed there first: conflicts in ";
const TOGETHER: &str = "together with the other work that landed there first, `";
const AGENT_TRIED: &str = " An agent already tried to fix it ";
const KEPT: &str = " Nothing is lost: ";
const OUTPUT: &str = "The command said:\n";
const PR_CLOSED: &str = " was closed without merging; the task is blocked.";

/// Why a verifier stopped, when it had got nowhere.
fn got_nowhere(b: &str) -> String {
    between(b, LAST_COMMAND, "`. Look at ")
        .map(|last| {
            tf!(
                "它很久没有进展，最后一条命令是 `{last}`。",
                " It had got nowhere for a long time; its last command was `{last}`."
            )
        })
        .unwrap_or_default()
}

pub(super) fn work(b: &str) -> Option<Said> {
    if let Some(rest) = b.strip_prefix(START) {
        let why = rest.split_once("\": ")?.1;
        let why = why.split_once(START_END).map_or(why, |(w, _)| w);
        let text = match cause(why) {
            (why, Some(how)) => tf!(
                "原因：{why}。\n{how}\n然后点「重试」。",
                "Why: {why}.\n{how}\nThen click “Try again”."
            ),
            (why, None) => tf!(
                "原因：{why}。\n在任务页改好，再点「重试」。",
                "Why: {why}.\nFix it on the task page, then click “Try again”."
            ),
        };
        return some(
            t!("启动不了", "Couldn't start"),
            text,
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
                "验收者没给结论就停了，任务还没验过。{}{others}",
                "The verifier stopped without a verdict, so the task is not checked yet.{}{others}",
                got_nowhere(b)
            ),
            Next::Verify,
        );
    }
    if b.starts_with("Verification of ") && b.contains(CUT_SHORT) {
        // An older Captain put the reason in brackets, and its cards stay open over an update.
        let why = between(b, CUT_SHORT_WHY, " Verify it again")
            .or_else(|| between(b, CUT_SHORT_OLD, "). Verify it again"))?;
        let (why, how) = cause(why);
        let how = how.map_or_else(String::new, |h| format!("\n{h}"));
        return some(
            t!("验收没有结论", "No verdict"),
            tf!(
                "Quoll 重启打断了验收，没能接着验：{why}。{how}",
                "A Quoll restart cut the check short and it could not go on: {why}.{how}"
            ),
            Next::Verify,
        );
    }
    if b.starts_with('"') && b.contains(MERGE) {
        return merge(b);
    }
    if b.starts_with('"') && (b.contains(OWN_PR) || b.contains(ON_PR)) {
        return two_prs(b);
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
    if b.starts_with(PICK_CUT) {
        let why = reason(between(b, PICK_CUT_WHY, PICK_CUT_END)?);
        return some(
            t!("评测选到一半断了", "Pick cut short"),
            tf!(
                "选定评测结果时 Quoll 停了，重启后也没能接着做完：{why}。\n没有删掉任何东西。到任务的评测页重新选一次。",
                "Quoll stopped while you were picking an eval result and could not finish it after the restart: {why}.\nNothing was deleted. Pick it again on the task's eval page."
            ),
            Next::OpenTask,
        );
    }
    if b.starts_with("Task ")
        && let Some((_, rest)) = b.split_once(UNVERIFIED).or_else(|| b.split_once(PASSED))
    {
        return super::prs::needs_you(rest)
            .or_else(|| left_open(rest))
            .or_else(|| offer(rest, b.contains(UNVERIFIED)))
            .or_else(|| delivery(rest));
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

/// Subtasks with a PR each, whose work conflicts.
fn two_prs(b: &str) -> Option<Said> {
    if b.contains(OWN_PR) {
        let (why, _) = conflict(between(b, OWN_PR, OWN_PR_END)?);
        return some(
            t!("两个 PR 冲突", "Two PRs conflict"),
            tf!(
                "它的 PR 和这个计划里另一个子任务的 PR 冲突：\n{why}\n先合并其中一个 PR，另一个的 agent 会接着解决冲突。",
                "Its PR conflicts with the PR of another subtask of this plan:\n{why}\nMerge one of the two first; the other one's agent then resolves the conflict."
            ),
            Next::OpenTask,
        );
    }
    let (why, tried) = conflict(between(b, ON_PR_WHY, ON_PR_END)?);
    some(
        t!("和下面的 PR 冲突", "Conflicts with the PR below"),
        tf!(
            "它的 PR 叠在另一个子任务的 PR 上，那个后来又改了，两边冲突：\n{why}{tried}\n重新打开任务，写清楚保留哪边，agent 会接着解决。",
            "Its PR is stacked on another subtask's, which was changed since, and the two conflict:\n{why}{tried}\nReopen the task and say which side to keep; an agent takes it from there."
        ),
        Next::OpenTask,
    )
}

fn merge(b: &str) -> Option<Said> {
    let what = b.split_once("): ")?.1;
    let (why, tried) = conflict(what.split_once(MERGE_END).map_or(what, |(w, _)| w));
    some(
        t!("合并冲突", "Merge conflict"),
        tf!(
            "做完了，但合不进上一级任务的代码：\n{why}{tried}\n重新打开任务，写清楚保留哪边，agent 会接着解决。",
            "Done, but it does not merge into the parent task's code:\n{why}{tried}\nReopen the task and say which side to keep; an agent takes it from there."
        ),
        Next::OpenTask,
    )
}

/// What conflicts, and how often an agent tried to solve it.
fn conflict(what: &str) -> (String, String) {
    let (what, tried) = match what.split_once(TRIED) {
        Some((w, n)) => (w, n.split(' ').next().unwrap_or_default()),
        None => (what, ""),
    };
    let files = what.trim().trim_end_matches('.');
    let why = match files.strip_prefix("conflicts in ") {
        Some(list) => bullets(list),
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
    (why, tried)
}

pub(super) fn bullets(files: &str) -> String {
    let lines: Vec<String> = files.split(", ").map(|f| format!("- {f}")).collect();
    lines.join("\n")
}

/// The last command on a line of its own, for the card's copy button. What to do after it may
/// follow; what a failed command printed does not count.
#[must_use]
pub fn command(text: &str) -> Option<&str> {
    let mut output = false;
    text.lines()
        .filter(|l| {
            output ^= l.starts_with("```");
            let known = ["git -C ", "git cherry-pick ", "ln -s ", "rm "];
            !output && known.iter().any(|c| l.starts_with(c))
        })
        .last()
}

fn left_open(rest: &str) -> Option<Said> {
    // The mark before it ends in the space this one starts with.
    let left = rest.trim_start().strip_prefix(LEFT_OPEN.trim_start())?;
    some(
        t!("有没做完的改动", "Unfinished changes"),
        tf!(
            "任务标成了完成，但有子任务没做完，改动留在它们自己的分支上，不会交付：\n{left}\n要接着做，重新打开这个任务。",
            "The task is marked done with unfinished subtasks. Their changes stay on their own branches and are not delivered:\n{left}\nTo go on with them, reopen the task."
        ),
        Next::OpenTask,
    )
}

/// Only verified work goes out by itself; for the rest the person decides here.
fn offer(rest: &str, unverified: bool) -> Option<Said> {
    let (rest, left) = rest.split_once(LEFT_OPEN).unwrap_or((rest, ""));
    let (branch, base) = rest.strip_prefix(OFFER)?.split_once(", not in ")?;
    let (base, late) = base.split_once(SINCE_ASKED).unwrap_or((base, ""));
    let base = base.trim_end_matches('.');
    let late = if late.is_empty() {
        String::new()
    } else {
        tf!(
            "\n上次问你以后又多了提交，所以没有合并，再问你一次：{late}",
            "\nCommits were added since you were last asked, so nothing was merged and you are asked again: {late}"
        )
    };
    let late = if left.is_empty() {
        late
    } else {
        tf!(
            "{late}\n没做完的子任务，改动留在各自的分支上，不会一起交付：\n{left}",
            "{late}\nUnfinished subtasks keep their changes on their own branches; those are not delivered:\n{left}"
        )
    };
    if !unverified {
        return some(
            t!("还没交付", "Not delivered"),
            tf!(
                "任务做完了，也通过了验收，但还没有交付。代码只在分支 {branch} 上，不在 {base} 里。{late}",
                "The task is done and passed its check, but it is not delivered. Its code is only on the branch {branch}, not in {base}.{late}"
            ),
            Next::Offer,
        );
    }
    some(
        t!("还没交付", "Not delivered"),
        tf!(
            "任务标成了完成，但没有通过验收，所以 Quoll 没有交付它。代码只在分支 {branch} 上，不在 {base} 里。{late}",
            "The task is marked done but did not pass a check, so Quoll did not deliver it. Its code is only on the branch {branch}, not in {base}.{late}"
        ),
        Next::Offer,
    )
}

/// The button that delivers it, with the answer it gives.
#[must_use]
pub fn deliver(offered: &[String]) -> (&'static str, &'static str) {
    if offered.iter().any(|o| o == MERGE_IT) {
        (t!("合入主分支", "Merge it"), MERGE_IT)
    } else {
        (t!("开 PR", "Open the PR"), OPEN_PR)
    }
}

/// Work of another task came along with a subtask moved from there; `never`: that task is cancelled.
fn borrowed(theirs: &str, never: bool, by_hand: &str) -> String {
    if never {
        return tf!(
            "任务做完了，但它的分支里还有一个已取消的任务的改动，合并会把它们一起带进主分支，所以没有合入：\n{theirs}\n移过来的工作是在这些改动上做的。可以一起合入，运行：{by_hand}",
            "The work is done, but its branch also holds work of a task that was cancelled, and merging would bring that along, so it is not merged:\n{theirs}\nWhat was moved here was built on it. If you want both, run:{by_hand}"
        );
    }
    tf!(
        "任务做完了，但它的分支里还有另一个没做完的任务的改动，合并会把它们一起带进主分支，所以没有合入：\n{theirs}\n移过来的工作是在这些改动上做的。等那个任务做完，再点「再试一次」；要现在一起合入，运行：{by_hand}",
        "The work is done, but its branch also holds work of another task that is not finished, and merging would bring that along, so it is not merged:\n{theirs}\nWhat was moved here was built on it. Click “Try again” once that task is finished, or merge it all now:{by_hand}"
    )
}

fn rewritten(back: &str, by_hand: &str) -> String {
    let back = bullets(back.trim_end_matches('.'));
    if by_hand.is_empty() {
        tf!(
            "任务做完了，但它跑着的时候主分支被改写了。任务的分支上还有主分支已经去掉的提交，合并会把它们带回来，所以没有合入：\n{back}\nQuoll 分不清哪些是任务自己的提交，需要你手动把它们挑到主分支上。",
            "The work is done, but the main branch was rewritten while the task ran. The task's branch still has commits that were taken out, and merging would bring them back, so it is not merged:\n{back}\nQuoll cannot tell the task's own commits apart, so pick them onto the main branch by hand."
        )
    } else {
        tf!(
            "任务做完了，但它跑着的时候主分支被改写了。任务的分支上还有主分支已经去掉的提交，合并会把它们带回来，所以没有合入：\n{back}\n只合入任务自己的提交，运行：{by_hand}",
            "The work is done, but the main branch was rewritten while the task ran. The task's branch still has commits that were taken out, and merging would bring them back, so it is not merged:\n{back}\nTo land only the task's own commits, run:{by_hand}"
        )
    }
}

/// Somebody deleted the task's branch while its work was still only there.
fn branch_gone(rest: &str) -> Option<String> {
    let branch = between(rest, "The branch ", BRANCH_GONE)?;
    let back = rest.split_once(PUT_BACK)?.1;
    Some(tf!(
        "任务做完了，但它的分支 {branch} 在交付之前被删掉了，所以没有东西可以交付。\n知道它最后一次提交的编号：把分支加回来，再点「再试一次」：\n{back}\n不知道：重新打开任务，让 agent 重做。",
        "The work is done, but its branch {branch} was deleted before it was delivered, so there is nothing to deliver.\nIf you know its last commit, put the branch back and click “Try again”:\n{back}\nIf not, reopen the task to have it done again."
    ))
}

/// The tree is done, by a pass or by the person accepting it, but its work did not leave Captain.
fn delivery(rest: &str) -> Option<Said> {
    if let Some(said) = undelivered(rest) {
        return Some(said);
    }
    // Said beside the reason, which is folded away (`quiet.rs`).
    let rest = rest
        .strip_suffix(KEEPS_TRYING)
        .map_or(rest, |r| r.trim_end());
    let mut next = Next::Deliver;
    let text = if let Some(why) = rest.strip_prefix(UNDELIVERED) {
        let why = reason(why.split_once(KEPT).map_or(why, |(w, _)| w));
        tf!(
            "任务做完了，但代码没能交付：{why}。\n代码还在任务的分支上。",
            "The work is done, but it could not be delivered: {why}.\nIt is still on the task's branch."
        )
    } else if let Some(text) = branch_gone(rest).or_else(|| theirs::rewritten(rest)) {
        text
    } else if let Some(text) = theirs::conflicting(rest).or_else(|| theirs::not_on_their_pr(rest)) {
        next = Next::OpenTask;
        text
    } else if rest.starts_with(PUSH) {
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
        // Files the merge would replace, on whichever card: git may not ask first.
        let mine = between(why, ALSO_ADDS, ". Move them away");
        let warn = mine.map_or_else(String::new, |files| {
            tf!(
                "仓库目录里还有没进 git 的文件会被合并覆盖，先把它们移走：{files}。",
                " Merging would also replace files of yours that are not in git, so move them away first: {files}."
            )
        });
        // "the work is on the branch …" comes after what went wrong.
        let what = why.split_once(KEPT).map_or(why, |(w, _)| w);
        // First: what the command printed may hold any of the other markers.
        if let Some(command) = between(why, TOGETHER, "` fails.") {
            let output = why.split_once(OUTPUT).map_or("", |(_, o)| o.trim());
            tf!(
                "任务做完了，单独检查也通过，但和先合入主分支的改动放在一起后，`{command}` 不通过，所以没有合入。重新打开任务，写清楚怎么处理。\n```\n{output}\n```",
                "The work is done and passed on its own, but together with what landed first `{command}` fails, so it is not merged. Reopen the task and say what to do.\n```\n{output}\n```"
            )
        } else if let Some(text) = checkout(why, &warn).or_else(|| unfinished(why)) {
            text
        } else if let Some((_, back)) = what
            .contains(REWRITTEN)
            .then(|| what.split_once(BACK))
            .flatten()
        {
            rewritten(back, &by_hand)
        } else if let Some((_, theirs)) = what
            .split_once(BORROWED)
            .and_then(|(_, w)| w.split_once(BRINGS))
        {
            borrowed(theirs.trim_end_matches('.'), why.contains(NEVER), &by_hand)
        } else if what.contains(ARCHIVED) {
            tf!(
                "任务做完了，但还没轮到它合并就被归档了，而别的改动已经先合进主分支，所以没有合入。取消归档后点「再试一次」，或者自己合并：{by_hand}",
                "The work is done, but the task was archived before its turn to be merged, and other work landed first, so it is not merged. Unarchive it and click “Try again”, or merge it yourself:{by_hand}"
            )
        } else if what.contains("has uncommitted changes") {
            tf!(
                "任务做完了，但仓库里有你没提交的改动，Quoll 不会碰它们，所以没有合并。{warn}先提交或 stash，再点「再试一次」，或者自己运行：{by_hand}",
                "The work is done, but the repository has uncommitted changes, which Quoll never touches, so it is not merged.{warn} Commit or stash them, then click “Try again”, or run:{by_hand}"
            )
        } else if what.contains("is on ") {
            tf!(
                "任务做完了，但仓库现在不在主分支上，Quoll 没有合并。{warn}切回主分支后点「再试一次」，或者自己运行：{by_hand}",
                "The work is done, but the repository is not on its main branch, so Quoll did not merge it.{warn} Switch back and click “Try again”, or run:{by_hand}"
            )
        } else if let Some(files) = mine {
            tf!(
                "任务做完了，但仓库目录里有些没进 git 的文件，和任务新加的文件重名：{files}。先把它们移走，再点「再试一次」，或者自己运行：{by_hand}",
                "The work is done, but the repository has files that are not in git and that the work also adds: {files}. Move them away, then click “Try again”, or run:{by_hand}"
            )
        } else if let Some(files) = between(why, SAME_LINES, KEPT) {
            next = Next::OpenTask;
            let files = files.split_once(AGENT_TRIED).map_or(files, |(f, _)| f);
            let files = bullets(files.trim_end_matches('.'));
            tf!(
                "任务做完了，但它和先合入主分支的另一个任务改了同样的地方：\n{files}\nagent 没能解决。重新打开任务，写清楚保留哪边；或者自己合并：{by_hand}",
                "The work is done, but another task that landed first changed the same lines:\n{files}\nAn agent could not settle it. Reopen the task and say which side to keep, or merge it yourself:{by_hand}"
            )
        } else {
            tf!(
                "任务做完了，但主分支在这期间往前走了，Quoll 没能把两边合到一起。代码还在任务的分支上，可以再试一次，或者自己合并：{by_hand}",
                "The work is done, but the main branch has moved on since and Quoll could not combine the two. The work is still on the task's branch. Try again, or merge it yourself:{by_hand}"
            )
        }
    };
    some(t!("没能交付", "Not delivered"), text, next)
}

#[cfg(test)]
#[path = "work_tests.rs"]
mod tests;
