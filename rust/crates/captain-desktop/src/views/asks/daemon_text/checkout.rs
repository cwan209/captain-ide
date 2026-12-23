//! Work that did not land because of what the person's own checkout is in: a merge with conflicts
//! left in it, or a submodule at another commit. "Commit or stash your changes" would be wrong
//! advice in both.

use super::between;
use super::work::bullets;
use crate::{t, tf};

const MIDDLE: &str = " is in the middle of ";
const WITH: &str = " with conflicts in: ";
const UNSOLVED: &str = " has conflicts that are not solved yet in: ";
const SOLVE: &str = ". Solve them";
const GIVE_UP: &str = "or give it up with `";
const LINKS: &str = "these submodules in ";
const AT_ANOTHER: &str = " asks for: ";
const ON_PURPOSE: &str = ". If that is not on purpose";
const BRING_BACK: &str = "bring them back with `";

/// A merge or rebase somebody left unfinished: the files with conflicts, as a list, and the command
/// that gives it up.
fn unfinished(why: &str) -> Option<(Option<String>, &str)> {
    let state = why.split_once(MIDDLE)?.1;
    let abort = between(state, GIVE_UP, "`")?;
    let files = between(state, WITH, SOLVE).filter(|_| state.contains(WITH));
    Some((files.map(bullets), abort))
}

/// The same in a task's own folder, which Captain merges the subtasks into. The daemon's English,
/// with its commands, stood in the middle of a Chinese card (exploratory test 12/23).
pub(super) fn half_merged(why: &str) -> Option<String> {
    let (files, abort) = unfinished(why)?;
    let place = why.split_once(MIDDLE)?.0;
    let files = files.map_or_else(String::new, |f| {
        tf!("有冲突的文件：\n{f}\n", "Files with conflicts:\n{f}\n")
    });
    Some(tf!(
        "子任务做完了，但没能合到这个任务里：它的文件夹里有一次 merge 或 rebase 还没结束。\n文件夹：{place}\n{files}先把它做完，不要把冲突标记提交进去。不想要了就运行 `{abort}`，但已经解决的部分也会丢掉。\n然后点「重新验收」，Captain 会先合并再验收。",
        "Subtasks are done, but not merged into this task: a merge or rebase in its folder is not finished.\nFolder: {place}\n{files}Finish it, without committing conflict markers. Or give it up with `{abort}`, which also drops what is solved so far.\nThen click “Verify again”: Captain merges first, then checks."
    ))
}

/// `warn`: files the merge would replace, for every such card.
pub(super) fn checkout(why: &str, warn: &str) -> Option<String> {
    let by_hand = why
        .rsplit_once("git -C ")
        .map(|(_, c)| format!("\ngit -C {c}"))
        .unwrap_or_default();
    if let Some(files) = between(why, UNSOLVED, SOLVE) {
        let files = bullets(files);
        return Some(tf!(
            "任务做完了，但仓库里还有没解决的冲突，所以没有合并：\n{files}\n先解决它们，不要把 <<<<<<< 这样的冲突标记提交进去，再提交或 stash。{warn}然后点「再试一次」，或者自己运行：{by_hand}",
            "The work is done, but the repository still has conflicts to solve, so it is not merged:\n{files}\nSolve them, without committing markers like <<<<<<<, then commit or stash the result.{warn} Then click “Try again”, or run:{by_hand}"
        ));
    }
    if why.contains(MIDDLE) {
        let (files, abort) = unfinished(why)?;
        let files = files.map_or_else(String::new, |files| {
            tf!(
                "，有冲突的文件：\n{files}\n",
                " with conflicts in:\n{files}\n"
            )
        });
        let end = if files.is_empty() {
            t!("。", ". ")
        } else {
            ""
        };
        return Some(tf!(
            "任务做完了，但仓库里有一次 merge 或 rebase 还没结束，所以没有合并{files}{end}先把它做完，不要把冲突标记提交进去；不想要了就运行 `{abort}`，但已经解决的部分也会丢掉。{warn}然后点「再试一次」，或者自己运行：{by_hand}",
            "The work is done, but it is not merged: a merge or rebase in the repository is not finished{files}{end}Finish it, without committing conflict markers, or give it up with `{abort}`, which also drops what is solved so far.{warn} Then click “Try again”, or run:{by_hand}"
        ));
    }
    if why.contains(LINKS) {
        let links = bullets(between(why, AT_ANOTHER, ON_PURPOSE)?);
        let back = between(why, BRING_BACK, "`")?;
        return Some(tf!(
            "任务做完了，但仓库里的子模块停在别的提交上，所以没有合并：\n{links}\n如果不是你有意的，运行 `{back}`；是有意的就提交它。{warn}然后点「再试一次」，或者自己运行：{by_hand}",
            "The work is done, but submodules in the repository are at another commit, so it is not merged:\n{links}\nIf that is not on purpose, run `{back}`; if it is, commit it.{warn} Then click “Try again”, or run:{by_hand}"
        ));
    }
    None
}

#[cfg(test)]
mod tests {
    use super::super::testkit::daemon_writes;
    use super::*;

    const KEEPS: &str = "Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main.";
    const RUN: &str = "git -C /w/app merge --no-edit captain/t_1";

    fn card(state: &str) -> String {
        let why =
            format!("merges finished work into main itself, but {state}. {KEEPS} Then run: {RUN}");
        let said = checkout(&why, "").unwrap();
        assert!(said.ends_with(&format!("\n{RUN}")), "{said}");
        said
    }

    #[test]
    fn each_says_what_has_to_happen_first() {
        let popped = card(
            "/w/app has conflicts that are not solved yet in: a.rs, b.rs. Solve them (do not commit the conflict markers), then commit or stash the result",
        );
        assert!(popped.contains("\n- a.rs\n- b.rs\n"), "{popped}");
        let merging = card(
            "/w/app is in the middle of a merge with conflicts in: a.rs. Solve them and finish it (do not commit the conflict markers), or give it up with `git -C /w/app merge --abort`",
        );
        assert!(merging.contains("\n- a.rs\n"), "{merging}");
        assert!(
            merging.contains("`git -C /w/app merge --abort`"),
            "{merging}"
        );
        let solved = card(
            "/w/app is in the middle of a rebase that is not finished. Finish it, or give it up with `git -C /w/app rebase --abort`",
        );
        assert!(solved.contains("rebase --abort`"), "{solved}");
        assert!(!solved.contains("\n- "), "{solved}");
        let links = card(
            "these submodules in /w/app are at another commit than main asks for: vendor/lib. If that is not on purpose, bring them back with `git -C /w/app submodule update vendor/lib`; if it is, commit it",
        );
        assert!(links.contains("\n- vendor/lib\n"), "{links}");
        assert!(links.contains("submodule update vendor/lib`"), "{links}");
        assert_eq!(checkout("/w/app has uncommitted changes.", ""), None);
    }

    #[test]
    fn the_daemon_still_writes_every_marker() {
        daemon_writes(&[
            (
                "git/checkout_state.rs",
                &[MIDDLE, WITH, UNSOLVED, SOLVE, GIVE_UP],
            ),
            ("git/land.rs", &[LINKS, AT_ANOTHER, ON_PURPOSE, BRING_BACK]),
        ]);
    }
}
