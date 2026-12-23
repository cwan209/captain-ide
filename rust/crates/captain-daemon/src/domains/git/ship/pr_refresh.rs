//! A PR's text goes on telling what its branch holds. It was written once, when the PR was opened:
//! later commits changed the work, and the PR still named what had been replaced (real use, 12/23).
//!
//! What the daemon wrote ends in a comment GitHub does not show, with who worded it and a digest of
//! the title and text. Text a person changed no longer fits its digest, and is theirs: it stays.

use std::path::Path;

use captain_core::Task;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::ShipTrees;
use super::units::Base;
use crate::domains::captain::checkpoint::hex_prefix;
use crate::domains::git::cmd::run_gh;

const MARK: &str = "<!-- captain-pr-text ";
const KEPT: &str = "The PR's title and text stay as they are: somebody changed them on GitHub, or they are from before Captain updated them.";

/// Who worded a PR. A worker may replace Captain's words, Captain never a worker's.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum By {
    Captain,
    Worker,
}

impl By {
    const fn name(self) -> &'static str {
        match self {
            Self::Captain => "captain",
            Self::Worker => "worker",
        }
    }
}

#[derive(Debug, Deserialize)]
struct Shown {
    title: String,
    body: String,
}

/// The digest of a title and text, blind to what GitHub does to line ends.
fn digest(title: &str, body: &str) -> String {
    let body = body.replace("\r\n", "\n");
    hex_prefix(
        &Sha256::digest(format!("{}\n{}", title.trim(), body.trim())),
        8,
    )
}

pub(super) fn signed(by: By, title: &str, body: &str) -> String {
    let body = body.trim_end();
    format!("{body}\n\n{MARK}{} {} -->", by.name(), digest(title, body))
}

/// The text without the daemon's mark, and who worded it; `None` when a person had a hand in it.
fn worded(title: &str, body: &str) -> Option<(By, String)> {
    let (text, mark) = body.rsplit_once(MARK)?;
    let (by, sum) = mark.trim().strip_suffix("-->")?.trim().split_once(' ')?;
    let by = [By::Captain, By::Worker]
        .into_iter()
        .find(|b| b.name() == by)?;
    (sum == digest(title, text)).then(|| (by, text.trim_end().to_owned()))
}

/// `gh api`'s path of a PR. Not `gh pr edit`: older versions also ask for Projects (classic), which
/// GitHub removed, and fail after that whatever they were told to change.
pub(super) fn api_path(url: &str) -> String {
    let path = url.trim_start_matches("https://github.com/");
    format!("repos/{}", path.replace("/pull/", "/pulls/"))
}

impl ShipTrees {
    /// Rewords the open PR at `url`; a part left out stays as it is. `false` when its words are not
    /// `by`'s to replace.
    async fn reword(
        &self,
        repo_p: &Path,
        url: &str,
        by: By,
        title: Option<&str>,
        body: Option<&str>,
    ) -> Result<bool, String> {
        let gh = self.gh(repo_p);
        let view = ["pr", "view", url, "--json", "title,body"];
        let now = Box::pin(run_gh(&view, &gh)).await;
        if now.code != 0 {
            return Err(now.stderr.trim().to_owned());
        }
        let now: Shown = serde_json::from_str(&now.stdout).map_err(|e| e.to_string())?;
        let Some((was, text)) = worded(&now.title, &now.body) else {
            return Ok(false);
        };
        if by == By::Captain && was != By::Captain {
            return Ok(false);
        }
        let title = title.unwrap_or(&now.title);
        let body = signed(by, title, body.unwrap_or(&text));
        if title == now.title && body == now.body.replace("\r\n", "\n") {
            return Ok(true);
        }
        let (title, body) = (format!("title={title}"), format!("body={body}"));
        let path = api_path(url);
        let edit = [
            "api", "-X", "PATCH", &path, "-f", &title, "-f", &body, "--silent",
        ];
        let done = Box::pin(run_gh(&edit, &gh)).await;
        if done.code != 0 {
            return Err(done.stderr.trim().to_owned());
        }
        Ok(true)
    }

    /// After a push to a PR that is open: Captain's own text again, from the commits there now. No
    /// card when it fails: the work is in the PR either way.
    pub(super) async fn refresh_text(&self, task: &Task, repo_p: &Path, base: &Base, url: &str) {
        let text = match self.whole_text(task, repo_p, base).await {
            Ok(t) => t,
            Err(e) => {
                tracing::warn!(task = task.id, error = %e, "no new text for a PR");
                return;
            }
        };
        let (title, body) = (Some(text.title.as_str()), Some(text.body.as_str()));
        if let Err(why) = self.reword(repo_p, url, By::Captain, title, body).await {
            tracing::warn!(task = task.id, url, why, "PR text not updated");
        }
    }

    /// A worker that runs `capi task pr` again with a title or text.
    pub(super) async fn worker_rewords(
        &self,
        task: &Task,
        repo_p: &Path,
        url: &str,
        title: Option<&str>,
        body: Option<&str>,
    ) {
        let said = match self.reword(repo_p, url, By::Worker, title, body).await {
            Ok(true) => return,
            Ok(false) => KEPT.to_owned(),
            Err(why) => format!("Could not change the PR's title and text: {why}"),
        };
        if let Err(e) = self.note(&task.id, said) {
            tracing::warn!(task = task.id, error = %e, "PR text not noted");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_text_is_the_daemons_until_a_person_changes_it() {
        let body = signed(By::Captain, "fix: a", "One.\n\nTwo.\n");
        let ours = |title: &str, body: &str| worded(title, body).map(|(by, _)| by);
        assert_eq!(
            worded("fix: a", &body),
            Some((By::Captain, "One.\n\nTwo.".to_owned()))
        );
        assert_eq!(
            ours("fix: a", &body.replace('\n', "\r\n")),
            Some(By::Captain)
        );
        assert_eq!(ours("fix: b", &body), None);
        assert_eq!(ours("fix: a", &body.replace("Two", "Three")), None);
        assert_eq!(ours("fix: a", &format!("{body}\nAnd this.")), None);
        assert_eq!(ours("fix: a", "One."), None);
        let theirs = signed(By::Worker, "fix: a", "One.");
        assert_eq!(ours("fix: a", &theirs), Some(By::Worker));
    }
}
