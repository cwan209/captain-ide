//! Tasks that stand still, and what Captain could not do on its own: check a task, collect the
//! subtasks' work, start an agent, use a connector.

use super::checkout::half_merged;
use super::runs::{TOO_OLD, too_old};
use super::start::cause;
use super::work::bullets;
use super::{Next, Said, between, reason, some};
use crate::{t, tf};

const STILL: &str = "Nothing is moving \"";
const ALSO: &str = "\nAlso standing still in this tree: ";
const NOT_CHECKED: &str = "it waits for its check, but no check is running.";
const NOT_HANDED_OVER: &str = "every subtask is finished, but the task itself was not checked.";
const NOT_PASSED: &str = "its check did not pass, and nobody took it up.";
const CHECK_SAID: &str = "The check said: ";
const HAVE_IT: &str = "\nHave what is missing done, ";
const NOT_ADOPTED: &str = "a version was picked from its trial, but the task was not finished.";
const NOT_STARTED: &str = "it is ready to start, but no agent has started on it.";
/// The answer the daemon takes to let such an agent go on (`scheduler/go_on.rs`).
pub const GO_ON: &str = "Go on";
const ENDED: &str = "its agent ended without handing it over.";
/// What the daemon says when that failed, and what follows it.
const NOT_RESUMED: &str = " It could not go on: ";
const LET_IT: &str = " Let it go on where it stopped";
const NOT_PLANNED: &str = "its leader ended before its plan was ready.";
const QUIET: &str = "its agent stopped without handing it over, and nobody took it up.";
const BLOCKED: &str = "its agent could not finish it and set it blocked, and nobody took it up.";
const HELD_UP: &str = "an agent set it blocked, which holds up everything under it.";
const WAITING: &str = "its agent waits for something in its terminal.";

const ONLY_DRAFTS: &str = "all that is left under it are drafts nobody approved.";
const DRAFTS: &str = "Drafts: ";

const NOT_PICKED: &str = "its eval has ended, and nobody picked a result.";
const NONE_PASSED: &str = "its eval has ended, and no result passed its check.";

const COULD_NOT: &str = "Quoll could not ";
const NOBODY_CHECKS: &str = " Nobody is checking the task now.";
const COLLECT: &str = "Quoll could not merge the finished subtasks of \"";
const AGAIN: &str = " It tries again when another subtask finishes";
const LEFT_OUT: &str = "Not verified: ";
const WITHOUT: &str = " would go out without finished work: ";
const LACKS: &str = " shows done, but its commits are not in ";
const CHANGED: &str = " changed while the task was being verified.";
const KEPT_IT: &str = " kept it on branch ";
const MOVED: &str = ", which was already finished: it shows done there, but ";
const MOVED_BRANCH: &str = " That work is on branch ";
const STACKED: &str = " stacked on it does not merge into ";
const REOPEN: &str = ". Reopen it (`capi";
const UNDELIVERED: &str = "An earlier Quoll stopped before it delivered finished work.";
const THEN_OPEN: &str = ", then open a pull request from ";
const DIED: &str = "Claude ended right after it started ";
const FOR_CAPTAIN: &str = "for Quoll itself";
/// Claude's own words for `--resume` with a conversation it does not have.
const NO_SESSION: &str = "No conversation found";
const LAST_WORDS: &str = "Its last words: ";
const HELD: &str = "Quoll starts no other agent";
const BY_ITSELF: &str = "Quoll tries it again by itself";
const SIGN_IN: &str = "Sign in to the connector \"";

pub(super) fn standing(b: &str) -> Option<Said> {
    if let Some(rest) = b.strip_prefix(STILL) {
        return still(rest);
    }
    if b.starts_with(COLLECT) {
        let why = between(b, "\" into its branch: ", AGAIN)?;
        let label = t!("子任务没合进来", "Subtasks not merged");
        if let Some(text) = half_merged(why) {
            return some(label, text, Next::Verify);
        }
        let why = reason(why);
        return some(
            label,
            tf!(
                "子任务做完了，但代码没能合到这个任务里：{why}。之后开始的子任务会缺这些代码。\n解决后点「重新验收」，Quoll 会先合并再验收。",
                "Subtasks are done, but their code could not be merged into this task: {why}. Subtasks that start now lack it.\nOnce that is settled, click “Verify again”: Quoll merges first, then checks."
            ),
            Next::Verify,
        );
    }
    if b.starts_with(COULD_NOT) && b.contains(NOBODY_CHECKS) {
        let why = b.split_once("\": ")?.1.split_once(NOBODY_CHECKS)?.0;
        // A hint in brackets that names a command is for an agent.
        let why = match why.rsplit_once(" (") {
            Some((w, hint)) if hint.contains("capi") => w,
            _ => why,
        };
        let (why, how) = cause(why);
        let how = how.map_or_else(String::new, |h| format!("\n{h}"));
        return some(
            t!("没法验收", "Couldn't check"),
            tf!(
                "验收没能进行：{why}。现在没有人在验收这个任务。{how}\n解决后点「重新验收」。",
                "The check could not run: {why}. Nobody is checking the task now.{how}\nOnce that is settled, click “Verify again”."
            ),
            Next::Verify,
        );
    }
    if b.starts_with(LEFT_OUT) {
        let names = left_out(b)?;
        return some(
            t!("缺了子任务的代码", "Subtask work missing"),
            tf!(
                "这些子任务显示已完成，但它们的代码不在这个任务里，所以没有验收：\n{names}\n代码没丢。重新打开子任务，让 agent 把代码合进来，再点「重新验收」。不要的话，就取消那个子任务。",
                "These subtasks show as done, but their code is not in this task, so it was not checked:\n{names}\nNothing is lost. Reopen the subtask and have its agent merge the code, then click “Verify again”. If you do not want it, cancel that subtask."
            ),
            Next::Verify,
        );
    }
    if b.starts_with("Task ") && b.contains(CHANGED) {
        return changed(b);
    }
    if b.starts_with('"') && b.contains(MOVED) {
        let (title, rest) = b[1..].split_once("\" was moved under \"")?;
        let to = rest.split_once('"')?.0;
        let branch = between(b, MOVED_BRANCH, ". ")?;
        return some(
            t!("代码没跟着移过来", "Work did not move along"),
            tf!(
                "「{title}」移到了已经完成的「{to}」下面。它显示已完成，但「{to}」交付的代码里没有它的部分。\n如果它原来所在的任务已经合入了它的代码，会随那个任务一起交付；否则要你手动合并分支 `{branch}`。",
                "“{title}” was moved under “{to}”, which was already finished. It shows as done, but what “{to}” delivered does not have its code.\nIf the task it came from has merged that code, it goes out with that task; otherwise merge the branch `{branch}` by hand."
            ),
            Next::OpenTask,
        );
    }
    if b.starts_with('"') && b.contains(STACKED) {
        let (base, why) = b.split_once(STACKED)?.1.split_once(": ")?;
        let why = why.split_once(REOPEN).map_or(why, |(w, _)| w);
        let why = match why.strip_prefix("conflicts in ") {
            Some(files) => bullets(files),
            None => reason(why.trim_start_matches("git said: ")),
        };
        return some(
            t!("PR 有冲突", "PR has conflicts"),
            tf!(
                "它下面的 PR 已经合并，但这个任务的 PR 合不进 {base}：\n{why}\n重新打开任务，让 agent 合入 {base} 并解决冲突，验收通过后 Quoll 会更新 PR。",
                "The PR below it was merged, but this task's PR does not merge into {base}:\n{why}\nReopen the task and have its agent merge {base} and settle the conflicts; Quoll updates the PR once it passes again."
            ),
            Next::OpenTask,
        );
    }
    if b.starts_with(UNDELIVERED) {
        return undelivered(b);
    }
    if let Some(rest) = b.strip_prefix(DIED) {
        return died(rest);
    }
    let name = b.strip_prefix(SIGN_IN)?.split_once('"')?.0;
    some(
        t!("要重新登录", "Sign in again"),
        tf!(
            "连接器「{name}」的登录过期或被撤销了，agent 现在用不了它。到连接器页重新登录，这张卡片会自己关掉。",
            "The sign-in of the connector “{name}” has expired or was revoked, so agents cannot use it. Sign in on the Connectors page; this card then closes by itself."
        ),
        Next::Connectors,
    )
}

/// The names in `"A" (branch x), "B" (branch y)`, one per line.
pub(super) fn left_out(b: &str) -> Option<String> {
    let names: Vec<String> = between(b, WITHOUT, LACKS)?
        .split("), ")
        .map(|n| n.rsplit_once(" (branch ").map_or(n, |(title, _)| title))
        .map(|title| format!("- {}", title.trim_matches('"')))
        .collect();
    Some(names.join("\n"))
}

/// `a, b and 3 more`, with the count in the app's language.
fn and_more(list: &str) -> String {
    let n = list
        .strip_suffix(" more")
        .and_then(|l| l.rsplit_once(" and "));
    match n {
        Some((named, n)) => tf!("{named} 等，另外还有 {n} 个", "{named} and {n} more"),
        None => list.to_owned(),
    }
}

/// The main task's check failed, and its leader let it lie or is gone.
fn not_passed(why: &str) -> Option<Said> {
    let said = between(why, CHECK_SAID, HAVE_IT)?;
    some(
        t!("验收没过", "Check not passed"),
        tf!(
            "子任务都完成了，但这个任务的验收没过，之后没人管。验收者说：\n{said}\n还缺什么就留句话；已经改好了，或者觉得验错了，就点「重新验收」。",
            "Every subtask is done, but the check of this task did not pass, and nothing has happened since. The checker said:\n{said}\nIf something is missing, say so; if it is fixed by now, or the checker is wrong, click “Verify again”."
        ),
        Next::Verify,
    )
}

/// "Go on" is all it needs: its agent ended, and can go on in its own conversation, or it is held up.
fn gone(why: &str) -> Option<&'static str> {
    if why.starts_with(ENDED) {
        return Some(t!(
            "agent 退出了，没说做没做完。看看做到哪一步了，没做完就点「接着做」。",
            "The agent ended without saying whether it is done. See how far it got; if it is not done, click “Go on”."
        ));
    }
    if why.starts_with(HELD_UP) {
        return Some(t!(
            "agent 说这个任务做不下去，把它标成了卡住，下面的子任务也都跟着停了。打开任务看看原因，解决了就点「接着做」。",
            "An agent marked this task blocked, so none of its subtasks can start. Open the task to see why; once that is settled, click “Go on”."
        ));
    }
    why.starts_with(NOT_PLANNED).then(|| {
        t!(
            "负责人还没写完计划就退出了。点「接着做」，让它把计划写完。",
            "The leader ended before its plan was ready. Click “Go on” to have it finish the plan."
        )
    })
}

fn still(rest: &str) -> Option<Said> {
    let (what, also) = rest.split_once(ALSO).unwrap_or((rest, ""));
    let why = what.split_once("): ")?.1;
    if why.starts_with(ONLY_DRAFTS) {
        let drafts = and_more(why.rsplit_once(DRAFTS)?.1.trim_end_matches('.'));
        return some(
            t!("草稿没批准", "Drafts not approved"),
            tf!(
                "这个任务停着：它下面只剩没批准的草稿 {drafts}。\n去计划页看看，要做就右键「批准并开始」，不要就删掉。",
                "This task stands still: all that is left under it are drafts you have not approved: {drafts}.\nOn the Plan page, right-click one to approve and start it, or delete it."
            ),
            Next::OpenPlan,
        );
    }
    if why.starts_with(NOT_PASSED) {
        return not_passed(why);
    }
    let start = Next::Start { leader: false };
    let (text, next) = if why.starts_with(NOT_CHECKED) {
        let text = t!(
            "任务在等验收，但没有验收在跑。点「重新验收」。",
            "The task waits for its check, but no check is running. Click “Verify again”."
        );
        (text, Next::Verify)
    } else if why.starts_with(NOT_HANDED_OVER) {
        let text = t!(
            "子任务都完成了，但这个任务本身还没验收。点「重新验收」。",
            "Every subtask is done, but the task itself was not checked. Click “Verify again”."
        );
        (text, Next::Verify)
    } else if why.starts_with(NOT_ADOPTED) {
        let text = t!(
            "评测里已经选了一个版本，但任务还没完成。点「重新验收」。",
            "You picked a version from the eval, but the task is not finished. Click “Verify again”."
        );
        (text, Next::Verify)
    } else if why.starts_with(NOT_PICKED) {
        let text = t!(
            "评测跑完了，还没有选结果。打开任务，选一个。",
            "The eval is done, but no result was picked. Open the task and pick one."
        );
        (text, Next::OpenTask)
    } else if why.starts_with(NONE_PASSED) {
        let text = t!(
            "评测跑完了，但没有一个结果通过验收。打开任务看看，可以挑一个接着改，也可以重新让 agent 做。",
            "The eval is done, but no result passed its check. Open the task: pick one to build on, or have an agent do it again."
        );
        (text, Next::OpenTask)
    } else if why.starts_with(NOT_STARTED) {
        let text = t!(
            "任务可以开始了，但没有 agent 在做。",
            "The task is ready, but no agent has started on it."
        );
        (text, start)
    } else if let Some(text) = gone(why) {
        (text, Next::Resume)
    } else if why.starts_with(QUIET) {
        let text = t!(
            "agent 停下来了，没说做没做完，之后也没人管。告诉它怎么接着做。",
            "The agent stopped without saying whether it is done, and nothing has happened since. Tell it how to go on."
        );
        (text, Next::OpenTask)
    } else if why.starts_with(BLOCKED) {
        let text = t!(
            "agent 说做不下去，把任务标成了卡住，之后没人管。打开任务看看原因，再告诉它怎么接着做。",
            "The agent could not finish and marked the task blocked, and nothing has happened since. Open the task to see why, then tell it how to go on."
        );
        (text, Next::OpenTask)
    } else if why.starts_with(WAITING) {
        let text = t!(
            "agent 在它的终端里等着什么，去看一眼。",
            "The agent waits for something in its terminal. Take a look."
        );
        (text, Next::Terminal)
    } else {
        return None;
    };
    let also = also.trim_end_matches('.');
    let also = if also.is_empty() {
        String::new()
    } else {
        let named = and_more(also);
        tf!(
            "\n同一棵任务树里也停着：{named}。",
            "\nAlso standing still in this tree: {named}."
        )
    };
    some(
        t!("任务停住了", "Standing still"),
        format!(
            "{}{also}",
            not_resumed(why).unwrap_or_else(|| text.to_owned())
        ),
        next,
    )
}

/// The person let the agent go on, and it could not.
fn not_resumed(why: &str) -> Option<String> {
    let (why, how) = cause(between(why, NOT_RESUMED, LET_IT)?);
    let how = how.map_or_else(String::new, |h| format!("{h}\n"));
    Some(tf!(
        "刚才没能让 agent 接着做：{why}。\n{how}解决后再点「接着做」。",
        "The agent could not go on: {why}.\n{how}Once that is settled, click “Go on” again."
    ))
}

fn changed(b: &str) -> Option<Said> {
    let files = and_more(b.split_once(": ")?.1.split_once(CHANGED)?.0);
    let branch = between(b, KEPT_IT, ". ")?;
    some(
        t!("验收时文件被改了", "Files changed during the check"),
        tf!(
            "验收的时候这些文件变了：{files}。Quoll 分不清是你改的还是验收者改的，所以先撤掉改动重新验收，改动存在分支 {branch} 上。\n如果是你改的，在仓库里运行这条命令拿回来：\ngit cherry-pick {branch}",
            "These files changed during the check: {files}. Quoll cannot tell whether you or the verifier did it, so it is checking again without the change, which is kept on the branch {branch}.\nIf it is yours, bring it back by running this in the repository:\ngit cherry-pick {branch}"
        ),
        Next::OpenTask,
    )
}

/// One entry per task: its title and the command that delivers it.
fn undelivered(b: &str) -> Option<Said> {
    let left: Vec<String> = b
        .split("\n\n- \"")
        .skip(1)
        .filter_map(|e| e.split_once("\": "))
        .map(|(title, how)| match how.split_once(THEN_OPEN) {
            Some((push, branch)) => tf!(
                "「{title}」：推上去后，从分支 {branch} 开一个 PR。\n{push}",
                "“{title}”: push it, then open a pull request from {branch}.\n{push}"
            ),
            None => tf!("「{title}」：\n{how}", "“{title}”:\n{how}"),
        })
        .collect();
    if left.is_empty() {
        return None;
    }
    let left = left.join("\n\n");
    some(
        t!("没能交付", "Not delivered"),
        tf!(
            "旧版本的 Quoll 停掉时，有做完的任务还没交付。代码只在任务自己的分支上，要交付就运行它的命令。\n\n{left}",
            "An older Quoll stopped before it delivered finished work. The code is only on each task's own branch; to deliver it, run its command.\n\n{left}"
        ),
        Next::OpenTask,
    )
}

/// `on "title" (exit code 1), before it did anything.`, what it printed, and what Captain does.
fn died(rest: &str) -> Option<Said> {
    let mut lines = rest.lines();
    let first = lines.next()?;
    let words = lines
        .next()?
        .strip_prefix(LAST_WORDS)
        .map(|w| format!("\n{w}"))
        .unwrap_or_default();
    let does = lines.next().unwrap_or_default();
    // Quoll does not try that conversation again (`captain/service/launch.rs`).
    if first.starts_with(FOR_CAPTAIN) && words.contains(NO_SESSION) {
        return some(
            t!("Quoll 要重新开始对话", "Quoll starts a new conversation"),
            t!(
                "Claude 找不到 Quoll 之前的对话了。给 Quoll 发条消息，它会开一段新的；之前说过的话它不记得，任务都还在。",
                "Claude no longer finds Quoll's earlier conversation. Send Quoll a message and it starts a new one; it does not remember what was said before, but the tasks are all there."
            )
            .to_owned(),
            Next::OpenTask,
        );
    }
    let old = if rest.ends_with(TOO_OLD) {
        too_old()
    } else {
        ""
    };
    let how = first
        .rsplit_once(" (")
        .and_then(|(_, h)| h.split_once(')'))
        .map_or("", |(h, _)| h)
        .replace("no exit code", t!("没有退出码", "no exit code"))
        .replace("exit code", t!("退出码", "exit code"))
        .replace("signal", t!("信号", "signal"));
    let (does, next) = if does.contains(HELD) {
        let text = t!(
            "连着两个任务都这样，所以 Quoll 先不启动别的 agent，隔一阵会自己再试一次。先确认 Claude 能正常打开，再点「继续启动」。",
            "Two tasks in a row ended like this, so Quoll starts no other agents for now and tries one again now and then. Make sure Claude opens normally, then click “Go on”."
        );
        (text, Next::GoOn)
    } else if does.contains(BY_ITSELF) {
        let text = t!(
            "Quoll 会自己再试，间隔越来越长，别的任务不受影响。",
            "Quoll tries again by itself, less and less often; other tasks go on."
        );
        (text, Next::OpenTask)
    } else if first.starts_with(FOR_CAPTAIN) {
        let text = t!(
            "先确认 Claude 能正常打开，再给 Quoll 发条消息。",
            "Make sure Claude opens normally, then send Quoll a message."
        );
        (text, Next::OpenTask)
    } else {
        let text = t!(
            "先确认 Claude 能正常打开，再点「重试」。",
            "Make sure Claude opens normally, then click “Try again”."
        );
        (text, Next::Start { leader: false })
    };
    some(
        t!("Claude 打不开", "Claude won't start"),
        tf!(
            "Claude 一启动就退出了（{how}），什么都没做。{words}{old}\n{does}",
            "Claude ended right after it started ({how}), before it did anything.{words}{old}\n{does}"
        ),
        next,
    )
}

#[cfg(test)]
#[path = "standing_tests.rs"]
mod tests;
