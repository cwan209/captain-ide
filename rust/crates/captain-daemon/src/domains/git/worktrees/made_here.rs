//! Whose commits a worktree's HEAD shows. A worker that only checked out somebody's branch to read
//! it had that branch taken for its own work and landed on main (exploratory G35, 12/22).

use std::collections::HashSet;
use std::path::Path;

use captain_protocol::CaptainError;

use super::Worktrees;

/// Commits that a task's branch would gain, by what its worktree's HEAD log says of them.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Whose {
    /// All made in this worktree, or there are none.
    Own,
    /// None made here: HEAD was only pointed at them.
    Visited { of: usize },
    /// Some made here, or nothing is known about them.
    Mixed { others: usize, of: usize },
}

impl Worktrees {
    /// Only the log of this worktree's HEAD tells: the author is the person's identity for every
    /// agent, and a branch from before the run may since have moved or gone.
    pub(super) async fn whose(
        &self,
        dir: &Path,
        head: &str,
        commits: &[&str],
    ) -> Result<Whose, CaptainError> {
        if commits.is_empty() {
            return Ok(Whose::Own);
        }
        let args = ["reflog", "show", "--format=%H %gs", "HEAD"];
        Ok(judge(&self.g(dir, &args).await?, head, commits))
    }
}

/// `log` has the newest entry first, as git prints it.
fn judge(log: &str, head: &str, commits: &[&str]) -> Whose {
    let mut made = HashSet::new();
    let mut seen = HashSet::new();
    let mut rebased = false;
    let mut before = "";
    for line in log.lines().rev() {
        let (sha, what) = line.split_once(' ').unwrap_or((line, ""));
        // Rewritten commits may be copies of somebody's, so they count as neither.
        let rewritten = what.starts_with("rebase") || what.starts_with("pull --rebase");
        rebased |= rewritten && commits.contains(&sha);
        let amends_others = what.starts_with("commit (amend)") && !made.contains(before);
        if creates(what) && !amends_others {
            made.insert(sha);
        }
        rebased |= amends_others && commits.contains(&sha);
        seen.insert(sha);
        before = sha;
    }
    let of = commits.len();
    let others = commits.iter().filter(|c| !made.contains(*c)).count();
    if others == 0 {
        Whose::Own
    } else if others == of && !rebased && seen.contains(head) {
        Whose::Visited { of }
    } else {
        Whose::Mixed { others, of }
    }
}

/// A HEAD log entry that made a commit, not one that moved to an existing commit.
fn creates(what: &str) -> bool {
    let (action, rest) = what.split_once(':').unwrap_or((what, ""));
    let rest = rest.trim();
    match action.split(' ').next().unwrap_or_default() {
        "commit" => true,
        "cherry-pick" | "revert" => rest != "fast-forward",
        "am" => true,
        "merge" | "pull" => rest.starts_with("Merge made by"),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_commit_counts_only_when_it_was_made_here() {
        let log = "\
c4 cherry-pick: fast-forward
c3 commit: mine
c2 checkout: moving from captain/t to feature/person
c1 ";
        assert_eq!(judge(log, "c3", &["c3"]), Whose::Own);
        assert_eq!(judge(log, "c2", &["c2", "c0"]), Whose::Visited { of: 2 });
        let mixed = Whose::Mixed { others: 1, of: 2 };
        assert_eq!(judge(log, "c3", &["c3", "c2"]), mixed);
        assert_eq!(judge(log, "c4", &["c4"]), Whose::Visited { of: 1 });
        // Without a log nothing is known.
        assert_eq!(judge("", "c3", &["c3"]), Whose::Mixed { others: 1, of: 1 });
    }

    #[test]
    fn merges_amends_and_rebases() {
        let log = "\
m2 merge feature/person: Fast-forward
m1 merge main: Merge made by the 'ort' strategy.
a2 commit (amend): mine, better
a1 commit: mine
c1 ";
        assert_eq!(judge(log, "m1", &["m1", "a2"]), Whose::Own);
        assert_eq!(judge(log, "m2", &["m2"]), Whose::Visited { of: 1 });
        for log in [
            "x2 commit (amend): theirs, reworded\nx1 checkout: moving from t to person",
            "x2 rebase (pick): theirs\nx1 rebase (start): checkout main",
        ] {
            let unknown = Whose::Mixed { others: 1, of: 1 };
            assert_eq!(judge(log, "x2", &["x2"]), unknown, "{log}");
        }
    }
}
