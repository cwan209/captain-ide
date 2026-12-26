//! A task's branch that did not go out because somebody else changed it on GitHub.

use super::between;
use super::work::bullets;
use crate::tf;

const REWROTE: &str = "somebody rewrote that branch there";
const IN_PLACE: &str = "in place of theirs: ";
const SAME_LINES: &str = "pushed commits to it there that change the same lines, in ";
const KEPT: &str = ". Nothing is lost: ";
const SEE: &str = "To see theirs: ";
const NOT_ON: &str = "latest commits are not on ";
const YET: &str = " yet: ";
const APART: &str = "the two do not go together by themselves";

/// The branch was force-pushed: which version stays is the person's choice.
pub(super) fn rewritten(rest: &str) -> Option<String> {
    let force = rest
        .contains(REWROTE)
        .then(|| rest.split_once(IN_PLACE))??
        .1;
    // Not on a line of its own: that would give the one command that overwrites a copy button.
    Some(tf!(
        "任务做完了，但有人在 GitHub 上强推改写了这个任务的分支，所以 Quoll 没有推送，也没有覆盖它。两边的代码都还在：任务的在本地分支上，对方的在 GitHub 上。\n留对方的：不用做什么。\n两边合起来：重新打开任务，写清楚保留什么。\n用任务的版本换掉对方的：运行 `{force}`。",
        "The work is done, but somebody force-pushed this task's branch on GitHub, so Quoll did not push and did not overwrite it. Both versions are still there: the task's on the local branch, theirs on GitHub.\nTo keep theirs: nothing to do.\nTo combine the two: reopen the task and say what to keep.\nTo replace theirs with the task's version: run `{force}`."
    ))
}

/// Commits on both sides that an agent could not bring together.
pub(super) fn conflicting(rest: &str) -> Option<String> {
    let files = bullets(between(rest, SAME_LINES, KEPT)?);
    let see = rest.split_once(SEE)?.1;
    Some(tf!(
        "任务做完了，但有人往它在 GitHub 上的分支推了提交，和任务改了同样的地方：\n{files}\nagent 没能解决。重新打开任务，写清楚保留哪边。看对方改了什么，运行：\n{see}",
        "The work is done, but somebody pushed commits to its branch on GitHub that change the same lines:\n{files}\nAn agent could not settle it. Reopen the task and say which side to keep. To see what they changed, run:\n{see}"
    ))
}

/// For the person's own PR, where somebody took commits out that the task still has.
pub(super) fn not_on_their_pr(rest: &str) -> Option<String> {
    let pr = rest.contains(APART).then(|| between(rest, NOT_ON, YET))??;
    let pr = match pr.rsplit_once("/pull/") {
        Some((_, number)) => format!("[#{number}]({pr})"),
        None => pr.to_owned(),
    };
    Some(tf!(
        "任务做完了，但最后几个提交还没推到 {pr}：这期间有人改过那个分支，两边不能自动合到一起。两边的代码都还在。重新打开任务，写清楚保留什么。",
        "The work is done, but its last commits are not on {pr} yet: somebody changed that branch meanwhile, and the two cannot be combined automatically. Both versions are still there. Reopen the task and say what to keep."
    ))
}

#[cfg(test)]
mod tests {
    use super::super::testkit::daemon_writes;
    use super::*;

    #[test]
    fn the_command_that_overwrites_gets_no_copy_button() {
        let push = "git -C /w push --force-with-lease=captain/t_1:abc origin captain/t_1";
        let card = rewritten(&format!(
            "Could not push captain/t_1 to origin: somebody rewrote that branch there (a force push), so it is not pushed. To put the task's version in place of theirs: {push}"
        ))
        .unwrap();
        assert!(card.contains(&format!("`{push}`")), "{card}");
        assert_eq!(super::super::command(&card), None);
    }

    #[test]
    fn a_conflict_names_the_files_and_how_to_look() {
        let log = "git -C /w log captain/t_1..origin/captain/t_1";
        let card = conflicting(&format!(
            "Could not push captain/t_1 to origin: somebody pushed commits to it there that change the same lines, in a.rs, b.rs. Nothing is lost: the task's work is on captain/t_1 here, theirs is on origin. Reopen the task and say which side to keep. To see theirs: {log}"
        ))
        .unwrap();
        assert!(card.contains("\n- a.rs\n- b.rs\n"), "{card}");
        assert_eq!(super::super::command(&card), Some(log));
    }

    #[test]
    fn work_that_is_not_on_their_pr_names_the_pr() {
        let card = not_on_their_pr("The task's latest commits are not on https://github.com/acme/app/pull/6 yet: somebody pushed to notes meanwhile, and the two do not go together by themselves. Nothing is lost: they are on quoll/t_1 here. Reopen the task and say what to keep.").unwrap();
        assert!(
            card.contains("[#6](https://github.com/acme/app/pull/6)"),
            "{card}"
        );
        assert!(!card.contains("quoll/t_1"), "{card}");
    }

    #[test]
    fn the_daemon_still_writes_every_marker() {
        daemon_writes(&[(
            "git/ship/theirs.rs",
            &[REWROTE, IN_PLACE, SAME_LINES, KEPT, SEE],
        )]);
        daemon_writes(&[("git/ship/push_to_pr.rs", &[NOT_ON, YET, APART])]);
    }
}
