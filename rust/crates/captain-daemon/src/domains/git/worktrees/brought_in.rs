//! Commits that only bring the default branch into a PR's branch, made by the daemon itself. The
//! person's word to merge that PR holds over them: in a round with real Claude (12/25) every PR that
//! was merged sent the next one back for another click, on work nobody had touched.

use std::path::Path;

use captain_protocol::CaptainError;
use serde::{Deserialize, Serialize};

use super::{Restacked, Worktrees};
use crate::domains::verify::in_flight::InFlightFile;

const FILE: &str = "main-brought-in.json";
/// Longer than any word of the person counts.
const KEPT_MS: i64 = 7 * 24 * 3_600_000;

/// What the branch was at before such a commit, and when that was made.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Before {
    sha: String,
    at_ms: i64,
}

pub(super) type BroughtIn = InFlightFile<Before>;

/// `worktrees_dir`: in the daemon's home, where the record goes too.
pub(super) fn record(worktrees_dir: &Path) -> BroughtIn {
    let home = worktrees_dir.parent().unwrap_or(worktrees_dir);
    let file = InFlightFile::named(home, FILE);
    file.load();
    file
}

/// What a branch that is at `head` now was at `since_ms`, when only the default branch was brought
/// in after that; else the last commit that is something else.
#[must_use]
pub fn before_main_came_in(home: &Path, head: &str, since_ms: i64) -> String {
    let made = BroughtIn::named(home, FILE).load();
    let mut sha = head;
    // Never round in a circle: a commit is older than what was made on it.
    for _ in 0..made.len() {
        match made.get(sha) {
            Some(b) if b.at_ms > since_ms => sha = &b.sha,
            _ => break,
        }
    }
    sha.to_owned()
}

fn now_ms() -> i64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    now.map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

impl Worktrees {
    /// Notes that `new` is `old` with `onto` merged in, if that is the default branch and it is
    /// `done`: another branch would bring in work that the person has not seen there.
    pub(super) async fn note_brought_in(
        &self,
        repo: &Path,
        (old, onto, new): (&str, &str, &str),
        done: Restacked,
    ) -> Result<Restacked, CaptainError> {
        if done != Restacked::Done {
            return Ok(done);
        }
        let default = self.default_branch(repo).await;
        let default = self.remote_ref(repo, &default).await;
        if self.is_ancestor(repo, onto, &default).await {
            let now = now_ms();
            let before = Before {
                sha: old.to_owned(),
                at_ms: now,
            };
            self.brought_in.update(|m| {
                m.retain(|_, b| now - b.at_ms <= KEPT_MS);
                m.insert(new.to_owned(), before);
            });
        }
        Ok(done)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_merges_of_main_after_the_word_are_passed_over() {
        let home = tempfile::tempdir().unwrap();
        let file = record(&home.path().join("worktrees"));
        let before = |sha: &str, at_ms| Before {
            sha: sha.into(),
            at_ms,
        };
        file.set("c", before("b", 30));
        file.set("b", before("a", 20));
        let at = |head: &str, since| before_main_came_in(home.path(), head, since);
        assert_eq!(at("c", 10), "a");
        // The person saw the first of them.
        assert_eq!(at("c", 20), "b");
        assert_eq!(at("c", 30), "c");
        // Somebody's own commit on top.
        assert_eq!(at("d", 10), "d");
    }
}
