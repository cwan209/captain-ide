//! Why a task or its agent could not start, where the daemon's hint is the way out. The card left
//! that hint out, as most name a `capi` command the page has a control for, and said to fix it on
//! the task page, where nothing helps (exploratory test 12/23).

use super::{between, reason};
use crate::{t, tf};

/// Before the hint.
const FIX: &str = " Fix: ";
const MOVED: &str = "Captain's folder was moved from ";
const MOVED_END: &str = ": this task's work is there";
const LINK: &str = "make a link at the old place, then restart the daemon: ";
const APART: &str = "waits for several subtasks whose branches conflict: ";
const NOT_MERGED: &str = " does not merge (";
const NAME_TAKEN: &str = "the repository has a branch named captain, ";
const RENAME: &str = "Rename it: ";
const SLOW: &str = "git took too long to put the files into ";
const SLOW_END: &str = " and was stopped";
const BUSY: &str = "a git command Captain started earlier ";

/// Why, and what to do about it where that is not on the task page.
pub(in crate::views::asks) fn cause(text: &str) -> (String, Option<String>) {
    known(text).map_or_else(
        || (reason(text.split_once(FIX).map_or(text, |(w, _)| w)), None),
        |(why, how)| (why, Some(how)),
    )
}

fn known(text: &str) -> Option<(String, String)> {
    if let Some((was, is)) = between(text, MOVED, MOVED_END).and_then(|m| m.split_once(" to ")) {
        let link = text.split_once(LINK)?.1.trim().trim_end_matches('.');
        return Some((
            tf!(
                "Captain 的文件夹从 {was} 移到了 {is}，git 还记着旧位置；什么都没丢",
                "Captain's folder was moved from {was} to {is}, and git still knows the old place; nothing is lost"
            ),
            tf!(
                "在旧位置放一个链接，再重启后台。在终端里运行：\n{link} && capi daemon restart",
                "Make a link at the old place, then restart the daemon. Run in a terminal:\n{link} && capi daemon restart"
            ),
        ));
    }
    if let Some(what) = between(text, APART, FIX) {
        let (branch, files) = what.split_once(NOT_MERGED)?;
        let files = files.trim_end_matches(['.', ')']);
        return Some((
            tf!(
                "它等的几个子任务改了同样的地方，合不到一起（{branch}：{files}）",
                "the subtasks it waits for changed the same places and do not merge together ({branch}: {files})"
            ),
            t!(
                "在计划页给这几个子任务排好先后，再重新打开后一个，让它的 agent 合并前一个的分支。",
                "On the Plan page, put those subtasks in order; then reopen the later one and tell its agent to merge the earlier one's branch."
            )
            .to_owned(),
        ));
    }
    if text.contains(NAME_TAKEN) {
        let rename = between(text, RENAME, FIX)?.trim_end_matches('.');
        return Some((
            t!(
                "仓库里有一个叫 captain 的分支，git 就建不了 Captain 自己的分支（captain/…）",
                "the repository has a branch named captain, so git cannot make Captain's own branches (captain/…)"
            )
            .to_owned(),
            tf!("给它改个名：\n{rename}", "Rename it:\n{rename}"),
        ));
    }
    if let Some(dir) = between(text, SLOW, SLOW_END) {
        return Some((
            tf!(
                "git 往 {dir} 里放文件太久，被停掉了；什么都没留下",
                "git took too long to put the files into {dir} and was stopped; nothing is left there"
            ),
            t!("可以直接再来一次。", "You can simply try again.").to_owned(),
        ));
    }
    text.contains(BUSY).then(|| {
        (
            t!(
                "之前的一条 git 命令还没结束，占着这个文件夹",
                "an earlier git command is still at work in its folder"
            )
            .to_owned(),
            t!("过一会儿再试。", "Give it a moment.").to_owned(),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::super::testkit::daemon_writes;
    use super::super::work::work;
    use super::*;

    fn card(why: &str) -> String {
        let body = format!(
            "Captain could not start \"Shop\": {why} Fix it and change the task (or start it by hand); Captain tries again only then, or after a daemon restart."
        );
        work(&body).unwrap().text
    }

    #[test]
    fn the_way_out_is_on_the_card() {
        assert_eq!(
            card(
                "Captain's folder was moved from /a/old to /a/new: this task's work is there, but git knows it at the old place. Nothing is lost. Fix: make a link at the old place, then restart the daemon: ln -s '/a/new' '/a/old'."
            ),
            "原因：Captain 的文件夹从 /a/old 移到了 /a/new，git 还记着旧位置；什么都没丢。\n在旧位置放一个链接，再重启后台。在终端里运行：\nln -s '/a/new' '/a/old' && capi daemon restart\n然后点「重试」。"
        );
        assert_eq!(
            card(
                "this task waits for several subtasks whose branches conflict: captain/t_2 does not merge (a.rs, b.rs). Fix: put those subtasks in order (`capi task block <first> <second>`), then reopen the second and tell its worker to merge the first one's branch."
            ),
            "原因：它等的几个子任务改了同样的地方，合不到一起（captain/t_2：a.rs, b.rs）。\n在计划页给这几个子任务排好先后，再重新打开后一个，让它的 agent 合并前一个的分支。\n然后点「重试」。"
        );
        let taken = card(
            "the repository has a branch named captain, and next to it git cannot make Captain's own branches (captain/<task>). Rename it: git -C /w/app branch -m captain <new name>.",
        );
        assert!(
            taken.contains("\ngit -C /w/app branch -m captain <new name>\n"),
            "{taken}"
        );
        let slow = card(
            "git took too long to put the files into /w/t_1 and was stopped (killed after 60 s); nothing is left there, so it can be started again. Fix: set CAPTAIN_GIT_WRITE_TIMEOUT_S.",
        );
        assert!(slow.contains("放文件太久"), "{slow}");
        let other = card("/w/app is not a git repository. Fix: capi task set --repo.");
        assert_eq!(
            other,
            "原因：/w/app 不是 git 仓库。\n在任务页改好，再点「重试」。"
        );
    }

    #[test]
    fn the_daemon_still_writes_every_marker() {
        daemon_writes(&[
            ("scheduler/stuck.rs", &[FIX]),
            ("asks.rs", &[FIX]),
            ("git/worktrees/moved.rs", &[MOVED, MOVED_END, LINK]),
            ("git/worktrees/pr_units.rs", &[APART, NOT_MERGED]),
            (
                "git/worktrees/making.rs",
                &[NAME_TAKEN, RENAME, SLOW, SLOW_END],
            ),
            ("git/leftover.rs", &[BUSY]),
        ]);
    }
}
