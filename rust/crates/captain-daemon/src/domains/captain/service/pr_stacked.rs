//! An order to merge a PR of Quoll that stood on another one. Once that is merged, `ship/stack.rs`
//! brings the default branch in and points it there, up to a minute later. "Merge the rest" came in
//! between and was refused, and nobody told Quoll when it could go on (real Claude, 12/25).

use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};
use tokio::time::{Instant, sleep};

use super::pr::{Seen, conflict, gh, look};
use crate::domains::git::ship::pr_buttons::repo_of;
use crate::domains::git::worktrees::is_task_branch;

/// Under the two minutes after which Claude gives up on a command.
const PATIENCE: Duration = Duration::from_secs(90);
const PAUSE: Duration = Duration::from_secs(2);

/// `seen`, or the PR as it is once it goes against another branch than that of a merged PR.
pub(super) async fn pointed_at_main(url: &str, seen: Seen) -> Result<Seen, CaptainError> {
    let below = seen.base_ref_name.clone();
    if !is_task_branch(&below) {
        return Ok(seen);
    }
    if !is_merged(url, &below).await? {
        return Err(conflict(format!(
            "it stands on the PR of {below}, which is not merged yet: merge that one first, then this one with the same words"
        )));
    }
    let end = Instant::now() + PATIENCE;
    while Instant::now() < end {
        sleep(PAUSE).await;
        let now = look(url).await?;
        if now.base_ref_name != below {
            return Ok(now);
        }
    }
    Err(conflict(
        "the PR below it was merged, and Quoll is still bringing the default branch into this one: \
         tell the person it follows, and run this again with the same words in a few minutes. If its \
         task is open again, its agent resolves a conflict first"
            .to_owned(),
    ))
}

async fn is_merged(url: &str, branch: &str) -> Result<bool, CaptainError> {
    let repo = repo_of(url).unwrap_or_default();
    let list = ["pr", "list", "--repo", repo, "--head", branch];
    let out = gh(&[&list[..], &["--state", "merged", "--json", "url"]].concat()).await?;
    let merged: Vec<serde_json::Value> = serde_json::from_str(&out.stdout)
        .map_err(|_| CaptainError::new(ErrorCode::Internal, "GitHub's answer could not be read"))?;
    Ok(!merged.is_empty())
}
