//! Whether anything but Captain's own check looks at the PRs of a repository.

use std::path::Path;

use captain_core::Core;
use captain_core::domains::wiki::ArtifactListParams;
use captain_protocol::CaptainError;

use super::pr_status::{PrStatus, pr_key_of, pr_status_of};
use crate::domains::subscriptions::pr_links::prs_in;

/// How a PR stands, as the source that looked at it last saw it.
pub fn last_seen(c: &Core, key: &str) -> Result<Option<PrStatus>, CaptainError> {
    Ok(last_look(c, key)?.map(|(_, s)| s))
}

/// The same, with when that was.
pub fn last_look(c: &Core, key: &str) -> Result<Option<(String, PrStatus)>, CaptainError> {
    let mut newest = None;
    for source in c.source_list()? {
        if let Some(it) = c.source_items(&source.id)?.remove(key)
            && let Some(status) = pr_status_of(&it.snapshot)
            && newest.as_ref().is_none_or(|(at, _)| *at < it.polled_at)
        {
            newest = Some((it.polled_at, status));
        }
    }
    Ok(newest)
}

/// Whether the sources see PRs, and all of them are in the repository of the one at `url`.
pub fn sees_only(c: &Core, url: &str) -> Result<bool, CaptainError> {
    let repo_of = |key: &str| key.rsplit_once('#').map(|(repo, _)| repo.to_lowercase());
    let Some(repo) = pr_key_of(url).and_then(|key| repo_of(&key)) else {
        return Ok(false);
    };
    let mut any = false;
    for source in c.source_list()? {
        for (key, it) in c.source_items(&source.id)? {
            if pr_status_of(&it.snapshot).is_none() {
                continue;
            }
            if repo_of(&key).is_none_or(|r| r != repo) {
                return Ok(false);
            }
            any = true;
        }
    }
    Ok(any)
}

/// Whether the PR at `url` was merged or closed when a source last looked. An artifact stays "open".
pub fn is_over(c: &Core, url: &str) -> Result<bool, CaptainError> {
    let Some((key, _)) = prs_in(url).into_iter().next() else {
        return Ok(false);
    };
    Ok(last_seen(c, &key)?.is_some_and(|s| s.state != "OPEN"))
}

/// The newest PR Captain opened for the task, and how it stands, as the sources last saw it.
pub fn newest_pr(
    c: &Core,
    task_id: &str,
) -> Result<Option<(String, Option<PrStatus>)>, CaptainError> {
    let prs = c.artifact_list(&ArtifactListParams {
        task_id: Some(task_id.to_owned()),
        root_id: None,
        kind: Some("pr".into()),
    })?;
    let Some((key, url)) = prs
        .iter()
        .filter(|a| a.created_by == "system")
        .find_map(|a| prs_in(&a.ref_).into_iter().next())
    else {
        return Ok(None);
    };
    let seen = last_seen(c, &key)?;
    Ok(Some((url, seen)))
}

/// Whether GitHub has reported checks on the task's PR: they can also come from outside the
/// repository.
pub fn checks_seen(c: &Core, task_id: &str) -> Result<bool, CaptainError> {
    let pr = newest_pr(c, task_id)?.and_then(|(_, s)| s);
    Ok(pr.is_some_and(|s| s.checks.is_some()))
}

/// Whether PRs of the repository in `dir` get checks: GitHub says nothing about a new PR's checks
/// until the first one has begun, and without any there is nothing to wait for.
#[must_use]
pub fn has_checks(dir: &Path) -> bool {
    std::fs::read_dir(dir.join(".github/workflows")).is_ok_and(|files| {
        files.flatten().any(|f| {
            f.path()
                .extension()
                .is_some_and(|e| e == "yml" || e == "yaml")
        })
    })
}
