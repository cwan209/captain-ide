//! Asking GitHub about PRs. "gh did not get an answer" is not "there is no such PR": taken for it,
//! one 502 opened a second PR for work that was merged, and a stacked PR against the merged branch
//! below it, where its work reaches nobody (exploratory MR47, 12/23).

use std::time::Duration;

use captain_protocol::{CaptainError, ErrorCode};

use super::offline::is_offline;
use crate::domains::git::cmd::{GhOptions, run_gh};

const UNSAID: &str = "GitHub did not say which PRs there are: ";

/// How long to wait before each new try.
const PAUSES: [Duration; 2] = [Duration::from_secs(1), Duration::from_secs(4)];

/// What `gh` answered, `None` when it cannot answer for this repository at all (an origin on this
/// disk, no login): there Captain goes on without PRs, as opening one says why.
pub(super) async fn ask(args: &[&str], gh: &GhOptions<'_>) -> Result<Option<String>, CaptainError> {
    Ok(answer(args, gh).await?.ok())
}

/// The same about a PR that somebody named: that `gh` cannot answer is an error there. Without a
/// login an agent heard that the person's open PR takes no more commits (exploratory test, 12/26).
pub(super) async fn about_named(args: &[&str], gh: &GhOptions<'_>) -> Result<String, CaptainError> {
    answer(args, gh).await?.map_err(|why| {
        CaptainError::new(ErrorCode::Internal, format!("{UNSAID}{why}")).with_hint(
            "this ran with the person's gh login and says nothing about the PR itself: ask the person to put that right, then run it again",
        )
    })
}

/// What `gh` answered, or why it cannot answer at all.
async fn answer(args: &[&str], gh: &GhOptions<'_>) -> Result<Result<String, String>, CaptainError> {
    let mut pauses = PAUSES.iter();
    loop {
        let out = Box::pin(run_gh(args, gh)).await;
        if out.code == 0 {
            return Ok(Ok(out.stdout));
        }
        let why = out.stderr.trim();
        if !out.timed_out && !is_offline(why) {
            return Ok(Err(why.to_owned()));
        }
        let Some(pause) = pauses.next() else {
            return Err(CaptainError::new(
                ErrorCode::Internal,
                format!("{UNSAID}{why}"),
            ));
        };
        tracing::warn!(why, "gh got no answer; asking again");
        tokio::time::sleep(*pause).await;
    }
}
