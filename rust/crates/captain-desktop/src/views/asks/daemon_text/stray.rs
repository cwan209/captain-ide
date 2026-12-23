//! Why a task's work was not looked at or delivered: its folder shows another branch, so what is
//! there may be somebody else's (`git/worktrees/stray.rs`).

use crate::{t, tf};

const IS_ON: &str = " is on ";
const DETACHED: &str = "a detached HEAD";
const NOT_ON: &str = ", not on ";
const BUSY: &str = ": a ";
const BUSY_END: &str = " there is not finished";
const HAS: &str = ", and has ";
const THE: &str = ", and the ";
const NOT_OURS: &str = " lacks are not this task's";
const UNKNOWN: &str = " lacks are not known to be this task's";
const COMMITS: &str = " commit(s) ";

/// The daemon's reason, without the folder and the task's own branch, which are long and are ids.
#[must_use]
pub fn stray(why: &str) -> Option<String> {
    let rest = why.split_once(IS_ON)?.1;
    let (state, commits) = rest
        .split_once(", and ")
        .map_or((rest, ""), |(s, _)| (s, &rest[s.len()..]));
    let place = |p: &str| match p.strip_prefix("branch ") {
        Some(b) => Some(tf!("分支 `{b}` 上", "the branch `{b}`")),
        None => (p == DETACHED)
            .then(|| t!("一个单独的提交上", "a single commit, on no branch").to_owned()),
    };
    let state = if let Some((p, op)) = state
        .strip_suffix(BUSY_END)
        .and_then(|s| s.rsplit_once(BUSY))
    {
        let place = place(p)?;
        tf!(
            "任务的文件夹停在{place}，有一次 {op} 还没做完。",
            "The task's folder is on {place}, and a {op} there is not finished."
        )
    } else {
        let place = place(state.split_once(NOT_ON)?.0)?;
        tf!(
            "任务的文件夹停在{place}，不是任务自己的分支。",
            "The task's folder is on {place}, not on the task's own branch."
        )
    };
    Some(format!("{state}{}", whose(commits)?))
}

/// The commits there that the task's branch does not have.
fn whose(s: &str) -> Option<String> {
    if s.is_empty() {
        return Some(String::new());
    }
    if let Some(rest) = s.strip_prefix(HAS) {
        let n = rest.split_once(COMMITS)?.0;
        return Some(tf!(
            "那里有 {n} 个提交还不在任务的分支上。",
            " It has {n} commits the task's branch does not have."
        ));
    }
    if s.ends_with(NOT_OURS) {
        let n = s.strip_prefix(THE)?.split_once(COMMITS)?.0;
        return Some(tf!(
            "那里的 {n} 个提交不是这个任务做的。",
            " The {n} commits there are not this task's."
        ));
    }
    let (some, all) = s
        .strip_suffix(UNKNOWN)?
        .strip_prefix(", and ")?
        .split_once(" of the ")?;
    let all = all.split_once(COMMITS)?.0;
    Some(tf!(
        "那里的 {all} 个提交里，有 {some} 个不确定是不是这个任务做的。",
        " Of the {all} commits there, {some} may not be this task's."
    ))
}

#[cfg(test)]
mod tests {
    use super::super::testkit::daemon_writes;
    use super::*;

    #[test]
    fn each_reason_reads_plainly() {
        let own = "captain/t_1";
        for (why, said) in [
            (
                format!("/w/t is on branch fix, not on {own}"),
                "任务的文件夹停在分支 `fix` 上，不是任务自己的分支。",
            ),
            (
                format!(
                    "/w/t is on a detached HEAD, not on {own}, and has 2 commit(s) {own} lacks"
                ),
                "任务的文件夹停在一个单独的提交上，不是任务自己的分支。那里有 2 个提交还不在任务的分支上。",
            ),
            (
                format!(
                    "/w/t is on branch fix, not on {own}, and the 3 commit(s) {own} lacks are not this task's"
                ),
                "任务的文件夹停在分支 `fix` 上，不是任务自己的分支。那里的 3 个提交不是这个任务做的。",
            ),
            (
                format!(
                    "/w/t is on branch fix: a rebase there is not finished, and 1 of the 3 commit(s) {own} lacks are not known to be this task's"
                ),
                "任务的文件夹停在分支 `fix` 上，有一次 rebase 还没做完。那里的 3 个提交里，有 1 个不确定是不是这个任务做的。",
            ),
        ] {
            assert_eq!(stray(&why).as_deref(), Some(said), "{why}");
        }
        assert_eq!(stray("the disk is on fire"), None);
    }

    #[test]
    fn the_daemon_still_writes_every_marker() {
        daemon_writes(&[(
            "git/worktrees/stray.rs",
            &[
                DETACHED, NOT_ON, BUSY, BUSY_END, HAS, THE, NOT_OURS, UNKNOWN, COMMITS,
            ],
        )]);
    }
}
