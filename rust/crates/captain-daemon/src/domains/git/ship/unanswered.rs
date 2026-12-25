//! A PR in trouble went back to its agent, and the agent changed nothing: it disagrees with the
//! reviewer, or the failing check has nothing to do with the task. Both are allowed, but the task
//! is done again and the PR still red, and why stood only in the task's log (exploratory test,
//! 12/23). The person hears it, in the agent's words. Not when the trouble is over by then: the
//! reviewer approved it after all, or the check passed when it ran again.

use std::path::Path;
use std::time::Duration;

use captain_core::Task;
use captain_protocol::{AskReason, CaptainError};

use super::ShipTrees;
use super::outgrown::{AT_BASE, BACK_NOTE, FROM, NEEDS_YOU};
use crate::domains::git::cmd::git_ok;
use crate::domains::git::send_back::logged;
use crate::domains::sources::pace::PrMoved;
use crate::domains::sources::pr_checks::last_look;
use crate::domains::sources::pr_status::{PrStatus, pr_key_of};

/// A card is read at a glance; the whole of it is in the task's report.
const SAID: usize = 400;

/// How long to wait for a new look at the PR.
const LOOKS: u32 = 60;
const LOOK_EVERY: Duration = Duration::from_millis(250);

/// The last time the PR went back, when nobody has asked the person since.
#[derive(Debug, PartialEq, Eq)]
struct Back {
    /// "review", "CI" or "conflict".
    kind: String,
    /// "@kim asked for changes".
    what: String,
    /// Where the branch was.
    from: String,
    /// It went back to have the base merged in: that merge is the answer.
    conflict: bool,
    /// The agent's last evidence since.
    said: Option<String>,
}

fn last_back(log: &[String]) -> Option<Back> {
    let mark = format!("note: {BACK_NOTE} ");
    let at = log.iter().rposition(|t| t.starts_with(&mark))?;
    let (note, since) = (log.get(at)?, log.get(at + 1..)?);
    if since.iter().any(|t| t.contains(NEEDS_YOU)) {
        return None;
    }
    let (kind, rest) = note.strip_prefix(&mark)?.split_once(": ")?;
    let (what, tail) = rest.split_once("; sent back to its agent")?;
    let from = tail.split_once(FROM)?.1.split_once(AT_BASE)?.0;
    let said = since
        .iter()
        .rev()
        .find_map(|t| t.strip_prefix("evidence: "));
    Some(Back {
        kind: kind.to_owned(),
        what: what.to_owned(),
        from: from.to_owned(),
        conflict: kind == "conflict",
        said: said.map(|s| {
            let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
            match line.char_indices().nth(SAID) {
                Some((end, _)) => format!("{}…", line.get(..end).unwrap_or_default()),
                None => line,
            }
        }),
    })
}

/// Whether GitHub, when last asked, no longer said what the PR went back for.
///
/// `from`: where the branch was. Checks that run on something newer have a result of their own, and
/// that is news: a card stood there while they ran, and they passed (real Claude, 12/26).
fn is_over(kind: &str, now: &PrStatus, from: &str) -> bool {
    match kind {
        "CI" if now.checks.as_deref() == Some("PENDING") => !now.head_sha.starts_with(from),
        "review" => now.review.as_deref() != Some("CHANGES_REQUESTED"),
        // One that runs again may fail again, and that is no news (`sources/known.rs`): nobody
        // would hear of it. Once it passes, the card goes.
        "CI" => matches!(now.checks.as_deref(), None | Some("SUCCESS")),
        "conflict" => now.mergeable == "MERGEABLE",
        _ => false,
    }
}

impl ShipTrees {
    /// What GitHub says of the PR at `url` now. Its agent ran the failed check again, it passed, and
    /// a minute later the person got a card that it failed (real Claude, 12/26).
    async fn seen_now(&self, url: &str) -> Result<Option<PrStatus>, CaptainError> {
        let Some(key) = pr_key_of(url) else {
            return Ok(None);
        };
        let look = || self.store.query(|c| last_look(c, &key));
        let mut last = look()?;
        let Some((before, _)) = last.clone() else {
            return Ok(None);
        };
        self.rt.bus.emit(&PrMoved);
        for _ in 0..LOOKS {
            tokio::time::sleep(LOOK_EVERY).await;
            last = look()?;
            if last.as_ref().is_none_or(|(at, _)| *at != before) {
                break;
            }
        }
        // Without a new answer the old one has to do.
        Ok(last.map(|(_, status)| status))
    }

    /// Tells the person when the agent of `task` left its PR in the trouble it was sent back for.
    pub(super) async fn unanswered(&self, task: &Task, repo: &str) -> Result<(), CaptainError> {
        let Some(back) = last_back(&logged(&self.store, &task.id)?) else {
            return Ok(());
        };
        let repo = Path::new(repo);
        let (branch, from) = (
            self.worktrees.branch_of(&task.id),
            format!("^{}", back.from),
        );
        let Some(pr) = self.last_pr(repo, &branch).await? else {
            return Ok(());
        };
        if pr.state != "OPEN" {
            return Ok(());
        }
        let base = self.worktrees.remote_ref(repo, &pr.base_ref_name).await;
        let base = format!("^{base}");
        // Any commit makes GitHub look at a conflict again, and one that is left is news again. With
        // none it stays the news Captain dealt with already, so nobody heard (exploratory LD51, 12/23).
        let any = ["rev-list", "--count", &branch, &from, "--"];
        // Not what a merge of the base brought in.
        let own = [
            "rev-list",
            "--count",
            "--no-merges",
            &branch,
            &from,
            &base,
            "--",
        ];
        let args: &[&str] = if back.conflict { &any } else { &own };
        let opts = self.worktrees.git_options(repo);
        if Box::pin(git_ok(repo, args, &opts)).await?.trim() != "0" {
            return Ok(());
        }
        let now = self.seen_now(&pr.url).await?;
        if now.is_some_and(|now| is_over(&back.kind, &now, &back.from)) {
            return Ok(());
        }
        let said = back
            .said
            .map_or(String::new(), |s| format!(" It said: {s}"));
        self.card(
            task,
            &format!(
                "{NEEDS_YOU}{}, and its agent changed nothing.{said}\nReopen the task and say what to do, or answer on the PR yourself.\n{}",
                back.what, pr.url
            ),
            &[],
            AskReason::PrNeedsYou,
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_last_trouble_and_what_its_agent_said_until_the_person_was_asked() {
        let back = |kind: &str, from: &str| {
            format!(
                "note: {BACK_NOTE} {kind}: @kim asked for changes; sent back to its agent (1 of 5){FROM}{from}{AT_BASE}bbb"
            )
        };
        let mut log = vec![
            back("review", "aaa"),
            "evidence: old".into(),
            back("review", "abc"),
            "evidence: I disagree:\n  names are never empty".into(),
            "note: Pushed captain/t_1; it already has a PR: u".into(),
        ];
        let want = Back {
            kind: "review".into(),
            what: "@kim asked for changes".into(),
            from: "abc".into(),
            conflict: false,
            said: Some("I disagree: names are never empty".into()),
        };
        assert_eq!(last_back(&log), Some(want));
        log.push(format!("note: {NEEDS_YOU}it"));
        assert_eq!(last_back(&log), None);
        log.push(back("conflict", "abc"));
        assert!(last_back(&log).is_some_and(|b| b.conflict));
        // Written before the note said where the branch was.
        log.push(format!(
            "note: {BACK_NOTE} CI: its CI fails; sent back to its agent (1 of 2){AT_BASE}bbb"
        ));
        assert_eq!(last_back(&log), None);
    }

    #[test]
    fn trouble_is_over_when_github_no_longer_says_so() {
        let now = |checks: &str, review: Option<&str>| PrStatus {
            state: "OPEN".into(),
            draft: false,
            checks: Some(checks.into()),
            review: review.map(str::to_owned),
            mergeable: "MERGEABLE".into(),
            head_sha: "abc".into(),
            base_ref: "main".into(),
            merge_commit: None,
        };
        let is_over = |kind: &str, now: &PrStatus| is_over(kind, now, "abc");
        let asked = now("FAILURE", Some("CHANGES_REQUESTED"));
        assert!(!is_over("review", &asked) && !is_over("CI", &asked));
        let fine = now("SUCCESS", Some("APPROVED"));
        assert!(is_over("review", &fine) && is_over("CI", &fine));
        assert!(is_over("conflict", &fine));
        for mergeable in ["CONFLICTING", "UNKNOWN"] {
            let mergeable = mergeable.to_owned();
            assert!(!is_over(
                "conflict",
                &PrStatus {
                    mergeable,
                    ..now("SUCCESS", None)
                }
            ));
        }
        // The reviewer took it back; the check runs again.
        let open = now("PENDING", None);
        assert!(is_over("review", &open) && !is_over("CI", &open));
        assert!(super::is_over("CI", &open, "0f3a"), "a push since");
    }
}
