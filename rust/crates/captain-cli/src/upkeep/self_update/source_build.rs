//! An install built from a commit (no `VERSION` file: `build-rust.ts` without `--version`, as on a
//! machine that runs main) has no version to compare a release with. Treating it as "anything goes"
//! replaced a main build with the older last release, so ask GitHub how the release's tag and the
//! installed commit relate instead.
//!
//! GitHub's answer is unsigned, but it only decides whether to go on: the tarball still has to pass
//! the signature check, and the worst a forged answer does is install a signed release.

use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;

use super::Fetch;
use crate::upkeep::layout::REPO;

/// How the release relates to the installed commit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Relation {
    /// The installed commit is older: the release is an upgrade.
    Older,
    /// The release is the installed commit, or older than it.
    SameOrNewer,
}

#[derive(Deserialize)]
struct Compare {
    status: String,
}

/// `v0.2.0` against build `3257c6c3a1b2` (or `…-dirty`, a build of that commit with local edits).
pub fn relation(
    fetch: &dyn Fetch,
    tag: &str,
    installed_hash: &str,
    allow_downgrade: bool,
) -> Result<Relation, CaptainError> {
    let commit = installed_hash
        .strip_suffix("-dirty")
        .unwrap_or(installed_hash);
    let unknown = |why: String| {
        if allow_downgrade {
            Ok(Relation::Older)
        } else {
            Err(CaptainError::new(
                ErrorCode::Conflict,
                format!(
                    "the installed build {installed_hash} is not a release, and {why}, so {tag} \
                     may be older than it"
                ),
            )
            .with_hint(format!(
                "repeat with --allow-downgrade to install {tag} anyway"
            )))
        }
    };
    if commit.is_empty() || !commit.chars().all(|c| c.is_ascii_hexdigit()) {
        return unknown(format!("{commit:?} is not a commit"));
    }
    let url = format!("https://api.github.com/repos/{REPO}/compare/{tag}...{commit}");
    let body = match fetch.get(&url) {
        Ok(b) => b,
        Err(e) => return unknown(format!("GitHub could not compare it with {tag} ({e})")),
    };
    let Ok(c) = serde_json::from_slice::<Compare>(&body) else {
        return unknown(format!("GitHub's comparison with {tag} was unreadable"));
    };
    // `ahead`: the installed commit holds the tag and more; `behind`: the tag holds it and more.
    match c.status.as_str() {
        "behind" => Ok(Relation::Older),
        "ahead" | "identical" => Ok(Relation::SameOrNewer),
        other => unknown(format!("it has {other} from {tag}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Answer(Result<&'static str, &'static str>);
    impl Fetch for Answer {
        fn get(&self, url: &str) -> Result<Vec<u8>, String> {
            assert!(url.ends_with("/compare/v0.2.0...3257c6c3a1b2"), "{url}");
            self.0
                .map(|s| format!("{{\"status\":\"{s}\"}}").into_bytes())
                .map_err(str::to_owned)
        }
    }

    #[test]
    fn github_status_decides() {
        let rel = |s, allow| relation(&Answer(Ok(s)), "v0.2.0", "3257c6c3a1b2", allow);
        assert_eq!(rel("behind", false).unwrap(), Relation::Older);
        assert_eq!(rel("ahead", false).unwrap(), Relation::SameOrNewer);
        assert_eq!(rel("identical", false).unwrap(), Relation::SameOrNewer);
        assert_eq!(rel("ahead", true).unwrap(), Relation::SameOrNewer);
        let e = rel("diverged", false).unwrap_err();
        assert_eq!(e.code(), ErrorCode::Conflict);
        assert!(e.body.message.contains("diverged"), "{}", e.body.message);
        assert_eq!(rel("diverged", true).unwrap(), Relation::Older);
    }

    #[test]
    fn a_dirty_build_compares_its_commit() {
        let r = relation(&Answer(Ok("ahead")), "v0.2.0", "3257c6c3a1b2-dirty", false);
        assert_eq!(r.unwrap(), Relation::SameOrNewer);
    }

    #[test]
    fn no_answer_refuses_unless_allowed() {
        let fetch = Answer(Err("404"));
        let e = relation(&fetch, "v0.2.0", "3257c6c3a1b2", false).unwrap_err();
        assert!(e.body.message.contains("404"), "{}", e.body.message);
        assert_eq!(
            relation(&fetch, "v0.2.0", "3257c6c3a1b2", true).unwrap(),
            Relation::Older
        );
        let odd = relation(&fetch, "v0.2.0", "not/a/hash", false).unwrap_err();
        assert!(
            odd.body.message.contains("not a commit"),
            "{}",
            odd.body.message
        );
    }
}
