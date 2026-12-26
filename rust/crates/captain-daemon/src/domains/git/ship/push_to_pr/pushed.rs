//! The commits Quoll itself put on the person's PRs. After "都合了吧，有冲突你解决" the merge of #60 was
//! refused for "a commit from after the person's words", and that commit was the solution they had
//! asked for (real Claude, 12/26).

use std::path::Path;

use crate::domains::verify::in_flight::InFlightFile;

const FILE: &str = "pushed-to-prs.json";
/// Longer than any word of the person counts.
const KEPT_MS: i64 = 7 * 24 * 3_600_000;

fn file(home: &Path) -> InFlightFile<i64> {
    let file = InFlightFile::named(home, FILE);
    file.load();
    file
}

pub(super) fn record(home: &Path, sha: &str, now_ms: i64) {
    file(home).update(|m| {
        m.retain(|_, at| now_ms - *at <= KEPT_MS);
        m.insert(sha.to_owned(), now_ms);
    });
}

/// Whether the commit `sha` got to a PR of the person's through `task push-to-pr`.
#[must_use]
pub fn went_by_us(home: &Path, sha: &str) -> bool {
    file(home).get(sha).is_some()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_what_quoll_pushed_lately_is_its_own() {
        let home = tempfile::tempdir().unwrap();
        record(home.path(), "a", 0);
        assert!(went_by_us(home.path(), "a"));
        assert!(!went_by_us(home.path(), "b"));
        record(home.path(), "b", KEPT_MS + 1);
        assert!(!went_by_us(home.path(), "a"));
    }
}
