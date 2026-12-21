//! Which release `capi upgrade` moves to: the tags GitHub lists, ordered by semver.

use captain_protocol::{CaptainError, ErrorCode};
use semver::Version;
use serde::Deserialize;

use super::Fetch;
use crate::upkeep::layout::REPO;

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
pub struct Release {
    pub tag_name: String,
    pub draft: bool,
    pub prerelease: bool,
}

/// `v0.2.0-pre.3` → 0.2.0-pre.3. Semver order: 0.2.0-pre.3 < 0.2.0-pre.10 < 0.2.0 < 0.3.0-pre.1.
#[must_use]
pub fn parse_version(tag: &str) -> Option<Version> {
    Version::parse(tag.strip_prefix('v').unwrap_or(tag)).ok()
}

/// What `capi upgrade` follows by default (Luke 12/21): main's signed prereleases
/// (`v0.2.1-main.202612210600`, published from the Mac mini when main is green), so the newest
/// non-draft release above the installed version, stable or not.
#[must_use]
pub fn pick_newest<'a>(list: &'a [Release], installed: Option<&Version>) -> Option<&'a str> {
    list.iter()
        .filter(|r| !r.draft)
        .filter_map(|r| Some((r, parse_version(&r.tag_name)?)))
        .filter(|(_, v)| installed.is_none_or(|i| v > i))
        .max_by(|a, b| a.1.cmp(&b.1))
        .map(|(r, _)| r.tag_name.as_str())
}

/// `--stable` (and install.sh): the release to update to, never one older than (or equal to) the
/// installed version.
///
/// - Installed is a prerelease: the newest release above it, stable or not, so a prerelease user
///   is not moved back to the last stable.
/// - Installed is stable, or its version is unknown (a build from before `VERSION`): the newest
///   stable release above it; only when the repository has no stable release at all, the newest
///   prerelease. install.sh, which has nothing installed to compare with, uses this last rule.
///
/// A release counts as a prerelease when GitHub marks it so or its tag says so. Drafts and tags
/// that are not semver are skipped.
#[must_use]
pub fn pick_release<'a>(list: &'a [Release], installed: Option<&Version>) -> Option<&'a str> {
    let published: Vec<(&Release, Version, bool)> = list
        .iter()
        .filter(|r| !r.draft)
        .filter_map(|r| {
            let v = parse_version(&r.tag_name)?;
            let pre = r.prerelease || !v.pre.is_empty();
            Some((r, v, pre))
        })
        .collect();
    let on_prerelease = installed.is_some_and(|i| !i.pre.is_empty());
    let any_stable = published.iter().any(|(_, _, pre)| !pre);
    published
        .iter()
        .filter(|(_, v, pre)| {
            installed.is_none_or(|i| v > i) && (on_prerelease || !any_stable || !pre)
        })
        .max_by(|a, b| a.1.cmp(&b.1))
        .map(|(r, _, _)| r.tag_name.as_str())
}

/// GitHub's `releases/latest` skips prereleases, so list.
/// `None`: nothing newer than the installed version.
pub fn latest_tag(
    fetch: &dyn Fetch,
    installed: Option<&Version>,
    stable: bool,
) -> Result<Option<String>, CaptainError> {
    let body = fetch
        .get(&format!(
            "https://api.github.com/repos/{REPO}/releases?per_page=100"
        ))
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("listing releases: {e}")))?;
    let list: Vec<Release> = serde_json::from_slice(&body)
        .map_err(|e| CaptainError::new(ErrorCode::Internal, format!("listing releases: {e}")))?;
    let pick = if stable { pick_release } else { pick_newest };
    match pick(&list, installed) {
        Some(tag) => Ok(Some(tag.to_owned())),
        None if installed.is_some() => Ok(None),
        None => Err(CaptainError::new(
            ErrorCode::NotFound,
            format!("{REPO} has no releases"),
        )),
    }
}
