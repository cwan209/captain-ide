//! Work that did not land because git did not finish in the person's own checkout, or could not
//! tell what state it is in: what is there now, and who has to do something.

use super::{between, reason};
use crate::tf;

const ITSELF: &str = "itself, but ";
const EARLIER: &str = "an earlier merge into ";
const LOCK: &str = "Git's lock is still there";
const REMOVE: &str = " run: rm ";
const NOT_YET: &str = "Captain could not put them back so far: ";
const HALF: &str = "a merge into ";
const NEITHER: &str = "which are neither the old nor the new version: ";
const UNKNOWN: &str = "git could not tell whether ";
const IS_CLEAN: &str = " is clean: ";
const TOO_LONG: &str = "git took too long to update ";
const REFUSED: &str = "git refused: ";
const KEPT: &str = " Nothing is lost: ";

pub(super) fn unfinished(body: &str) -> Option<String> {
    let b = body.split_once(ITSELF)?.1;
    // The last one: a card may show how to look at the files first.
    let by_hand = b
        .rsplit_once("git -C ")
        .map(|(_, c)| format!("\ngit -C {c}"))
        .unwrap_or_default();
    if b.starts_with(EARLIER) {
        if b.contains(LOCK) {
            let lock = between(b, REMOVE, "\n")?;
            return Some(tf!(
                "任务做完了，但上次合并到一半断了，仓库里有些文件可能已经是新版本，先不要在那里提交。git 的锁文件还在，它也可能是你自己的 git 留下的，所以 Captain 不会删。确认你没有 git 命令在那里运行后，执行：\nrm {lock}\n之后 Captain 会把文件恢复好，再自动合并。",
                "The work is done, but an earlier merge was cut off, so some files in the repository may be the new version already: do not commit there yet. Git's lock file is still there. It could be your own git's, so Captain does not remove it. Once no git command of yours is running there, run:\nrm {lock}\nCaptain then puts the files back and merges by itself."
            ));
        }
        let why = reason(between(b, NOT_YET, KEPT)?);
        return Some(tf!(
            "任务做完了，但上次合并到一半断了，仓库里有些文件可能已经是新版本，先不要在那里提交。Captain 还没能把它们恢复：{why}。解决后 Captain 会自动恢复并合并。",
            "The work is done, but an earlier merge was cut off, so some files in the repository may be the new version already: do not commit there yet. Captain could not put them back so far: {why}. Once that is settled, Captain puts them back and merges by itself."
        ));
    }
    if b.starts_with(HALF) {
        let files = between(b, NEITHER, KEPT)?.trim_end_matches('.');
        let files: Vec<String> = files.split(", ").map(|f| format!("- {f}")).collect();
        let files = files.join("\n");
        return Some(tf!(
            "任务做完了，但合并没有完成。git 写过的文件已经恢复，只有这些没动，因为它们既不是旧版本也不是新版本：\n{files}\n先看看它们，改好后提交或 stash，再运行：{by_hand}",
            "The work is done, but the merge did not finish. What git had written is put back, except these files, which are neither the old nor the new version:\n{files}\nLook at them, commit or stash them once they are as you want, then run:{by_hand}"
        ));
    }
    if b.starts_with(UNKNOWN) {
        let why = reason(between(b, IS_CLEAN, KEPT)?);
        return Some(tf!(
            "任务做完了，但 git 没能查出仓库里有没有未提交的改动，所以没有合并：{why}。可以自己运行：{by_hand}",
            "The work is done, but git could not tell whether the repository has uncommitted changes, so it is not merged: {why}. To merge it yourself, run:{by_hand}"
        ));
    }
    if b.starts_with(TOO_LONG) {
        return Some(tf!(
            "任务做完了，但 git 合并时太久没有结束，被停掉了。仓库里的文件和之前一样。可以自己运行：{by_hand}",
            "The work is done, but git took too long to merge it and was stopped. The files in the repository are as they were before. To merge it yourself, run:{by_hand}"
        ));
    }
    let why = reason(between(b.strip_prefix(REFUSED)?, "", KEPT)?);
    Some(tf!(
        "任务做完了，但 git 没有合并：{why}。解决后运行：{by_hand}",
        "The work is done, but git did not merge it: {why}. Once that is settled, run:{by_hand}"
    ))
}

#[cfg(test)]
mod tests {
    use super::super::testkit::daemon_writes;
    use super::*;

    const KEEPS: &str = "Nothing is lost: the work is on the branch captain/t_1. New tasks start without it until it is in main.";
    const RUN: &str = "git -C /w/app merge --no-edit captain/t_1";

    fn card(why: &str) -> String {
        unfinished(&format!(
            "There is no PR host, so Captain merges finished work into main itself, but {why}"
        ))
        .unwrap()
    }

    #[test]
    fn each_says_what_state_the_checkout_is_in() {
        let lock = card(&format!(
            "an earlier merge into /w/app was cut off, so some files there may be the new version already: do not commit there yet. Git's lock is still there, and Captain does not remove it, as it could be yours. {KEEPS} If no git command of yours is running there, run: rm /w/app/.git/index.lock\nCaptain then tries again by itself."
        ));
        assert!(lock.contains("\nrm /w/app/.git/index.lock\n"), "{lock}");
        let not_yet = card(&format!(
            "an earlier merge into /w/app was cut off, so some files there may be the new version already: do not commit there yet. Captain could not put them back so far: disk full. {KEEPS} Once that is settled, Captain then tries again by itself."
        ));
        assert!(
            not_yet.contains("disk full") && !not_yet.contains("captain/t_1"),
            "{not_yet}"
        );
        let half = card(&format!(
            "a merge into /w/app did not finish. Captain put back what git had written, but not these files, which are neither the old nor the new version: a.rs, b.rs. {KEEPS} Look at them with `git -C /w/app diff`, and once they are as you want them, commit or stash them and run: {RUN}"
        ));
        assert!(half.contains("\n- a.rs\n- b.rs\n"), "{half}");
        assert!(half.ends_with(&format!("\n{RUN}")), "{half}");
        for (why, shown) in [
            (
                format!(
                    "git could not tell whether /w/app is clean: bad index. {KEEPS} To merge it: {RUN}"
                ),
                "bad index",
            ),
            (
                format!(
                    "git took too long to update /w/app and was stopped. The files there are as they were before. {KEEPS} Then run: {RUN}"
                ),
                "",
            ),
            (
                format!("git refused: fatal: main.lock is on the way. {KEEPS} Then run: {RUN}"),
                "main.lock is on the way",
            ),
        ] {
            let said = card(&why);
            assert!(said.contains(shown), "{said}");
            assert!(said.ends_with(&format!("\n{RUN}")), "{said}");
        }
        assert_eq!(unfinished("itself, but /w/app is on x."), None);
    }

    #[test]
    fn the_daemon_still_writes_every_marker() {
        daemon_writes(&[(
            "git/land.rs",
            &[
                EARLIER, LOCK, REMOVE, NOT_YET, HALF, NEITHER, UNKNOWN, IS_CLEAN, TOO_LONG, REFUSED,
            ],
        )]);
    }
}
