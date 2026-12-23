//! A PR in trouble went back to its agent, and the agent changed nothing: it disagrees with the
//! reviewer, or the failing check has nothing to do with the task. Both are allowed, but the task
//! is done again and the PR still red, and why stood only in the task's log (exploratory test,
//! 12/23). The person hears it, in the agent's words.

use std::path::Path;

use captain_core::Task;
use captain_protocol::{AskReason, CaptainError};

use super::ShipTrees;
use super::outgrown::{AT_BASE, BACK_NOTE, FROM, NEEDS_YOU};
use crate::domains::git::cmd::git_ok;
use crate::domains::git::send_back::logged;
use crate::domains::git::worktrees::branch_of;

/// A card is read at a glance; the whole of it is in the task's report.
const SAID: usize = 400;

/// The last time the PR went back, when nobody has asked the person since.
#[derive(Debug, PartialEq, Eq)]
struct Back {
    /// "@kim asked for changes".
    what: String,
    /// Where the branch was.
    from: String,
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
    // A conflict is solved by a merge, and a next one is reported again.
    if kind == "conflict" {
        return None;
    }
    let (what, tail) = rest.split_once("; sent back to its agent")?;
    let from = tail.split_once(FROM)?.1.split_once(AT_BASE)?.0;
    let said = since
        .iter()
        .rev()
        .find_map(|t| t.strip_prefix("evidence: "));
    Some(Back {
        what: what.to_owned(),
        from: from.to_owned(),
        said: said.map(|s| {
            let line = s.split_whitespace().collect::<Vec<_>>().join(" ");
            match line.char_indices().nth(SAID) {
                Some((end, _)) => format!("{}…", line.get(..end).unwrap_or_default()),
                None => line,
            }
        }),
    })
}

impl ShipTrees {
    /// Tells the person when the agent of `task` left its PR in the trouble it was sent back for.
    pub(super) async fn unanswered(&self, task: &Task, repo: &str) -> Result<(), CaptainError> {
        let Some(back) = last_back(&logged(&self.store, &task.id)?) else {
            return Ok(());
        };
        let repo = Path::new(repo);
        let (branch, from) = (branch_of(&task.id), format!("^{}", back.from));
        let Some(pr) = self.last_pr(repo, &branch).await? else {
            return Ok(());
        };
        if pr.state != "OPEN" {
            return Ok(());
        }
        let base = self.worktrees.remote_ref(repo, &pr.base_ref_name).await;
        let base = format!("^{base}");
        // Not what a merge of the base brought in.
        let args = [
            "rev-list",
            "--count",
            "--no-merges",
            &branch,
            &from,
            &base,
            "--",
        ];
        let opts = self.worktrees.git_options(repo);
        if Box::pin(git_ok(repo, &args, &opts)).await?.trim() != "0" {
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
            Some(AskReason::PrNeedsYou),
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
            what: "@kim asked for changes".into(),
            from: "abc".into(),
            said: Some("I disagree: names are never empty".into()),
        };
        assert_eq!(last_back(&log), Some(want));
        log.push(format!("note: {NEEDS_YOU}it"));
        assert_eq!(last_back(&log), None);
        log.push(back("conflict", "abc"));
        assert_eq!(last_back(&log), None);
        // Written before the note said where the branch was.
        log.push(format!(
            "note: {BACK_NOTE} CI: its CI fails; sent back to its agent (1 of 2){AT_BASE}bbb"
        ));
        assert_eq!(last_back(&log), None);
    }
}
