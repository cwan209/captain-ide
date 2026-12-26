//! A PR's text goes on telling what its branch holds. It was written once, when the PR was opened:
//! later commits changed the work, and the PR still named what had been replaced (real use, 12/23).
//!
//! What the daemon wrote ends in a comment GitHub does not show, with who worded it and digests of
//! the title and the text. What a person changed no longer fits its digest, and is theirs: it stays.

use std::path::Path;

use captain_core::{Core, ReadEventsParams, Task};
use captain_protocol::CaptainError;
use serde::Deserialize;
use sha2::{Digest, Sha256};

use super::ShipTrees;
use super::pr_checked::{self, Renewed};
use super::units::Base;
use crate::domains::captain::checkpoint::hex_prefix;
use crate::domains::git::cmd::run_gh;

const MARK: &str = "<!-- captain-pr-text ";
const KEPT: &str = "What somebody changed of the PR's title and text on GitHub stays as it is, and so does a PR from before Quoll updated them.";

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

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
struct Shown {
    title: String,
    body: String,
}

/// A digest blind to what GitHub does to line ends.
pub(super) fn digest(text: &str) -> String {
    hex_prefix(
        &Sha256::digest(text.replace("\r\n", "\n").trim().as_bytes()),
        8,
    )
}

fn mark(by: By, title: &str, text: &str) -> String {
    format!("{MARK}{} {title} {text} -->", by.name())
}

pub(super) fn signed(by: By, title: &str, body: &str) -> String {
    let body = body.trim_end();
    format!("{body}\n\n{}", mark(by, &digest(title), &digest(body)))
}

/// What the daemon's mark says of a PR as it is now.
#[derive(Debug, PartialEq, Eq)]
struct Worded {
    by: By,
    /// The digests of the title and the text the daemon gave it.
    title: String,
    text: String,
}

/// `None` without a mark.
fn worded(body: &str) -> Option<(Worded, &str)> {
    let (text, mark) = body.rsplit_once(MARK)?;
    let mut words = mark.split_once("-->")?.0.split_whitespace();
    let by = words.next()?;
    let by = [By::Captain, By::Worker]
        .into_iter()
        .find(|b| b.name() == by)?;
    let (title, said) = (words.next()?.to_owned(), words.next()?.to_owned());
    Some((
        Worded {
            by,
            title,
            text: said,
        },
        text,
    ))
}

/// The title and body `now` becomes, and whether something had to stay: what a person changed is
/// theirs, title and text each for itself. With only the title theirs, the text still told of a
/// PR two commits ago (real use, 12/23). `None`: nothing here is `by`'s to replace.
fn rewritten(
    now: &Shown,
    by: By,
    title: Option<&str>,
    text: Option<&str>,
) -> Option<(Shown, bool)> {
    let (was, old) = worded(&now.body)?;
    if by == By::Captain && was.by != By::Captain {
        return None;
    }
    let mine = (
        was.title == digest(&now.title),
        // Something written after the mark is the person's too.
        was.text == digest(old) && now.body.trim_end().ends_with("-->"),
    );
    if mine == (false, false) {
        return None;
    }
    let kept = (title.is_some() && !mine.0) || (text.is_some() && !mine.1);
    // A subtask added later is no reason to count commits in a title that says what the PR is
    // (real Claude, 12/25).
    let counted = |t: &str| {
        t.strip_prefix(now.title.as_str())
            .is_some_and(|rest| rest.starts_with(" (and "))
    };
    let title = title
        .filter(|t| mine.0 && !counted(t))
        .unwrap_or(&now.title)
        .to_owned();
    // The digest of a part that is the person's goes on not fitting.
    let title_sum = if mine.0 { digest(&title) } else { was.title };
    let body = if mine.1 {
        let text = text.unwrap_or(old).trim_end();
        format!("{text}\n\n{}", mark(by, &title_sum, &digest(text)))
    } else {
        let (head, tail) = now.body.rsplit_once(MARK)?;
        let after = tail.split_once("-->")?.1;
        format!("{head}{}{after}", mark(by, &title_sum, &was.text))
    };
    Some((Shown { title, body }, kept))
}

/// The PR with what the check found now, whoever wrote the words around it: a worker leaves it out,
/// as it can't know it yet, and a reviewer missed it (real Claude, 12/23). `ours`: the daemon or an
/// agent opened the PR. `None`: there is nothing to renew, or somebody took it out, with all the rest or alone,
/// or changed it.
fn with_check(now: &Shown, checked: &str, ours: bool) -> Option<Shown> {
    if checked.is_empty() || now.body.trim().is_empty() {
        return None;
    }
    let body = now.body.replace("\r\n", "\n");
    let shown = |body: String| Shown {
        title: now.title.clone(),
        body,
    };
    let Some((was, old)) = worded(&body) else {
        // Not even the mark is left: an agent wrote the text anew.
        return match pr_checked::renewed(&body, checked) {
            Renewed::Yes(text) => ours.then(|| shown(text)),
            Renewed::Missing => ours.then(|| shown(pr_checked::below(&body, checked))),
            Renewed::Theirs => None,
        };
    };
    let after = body.rsplit_once(MARK)?.1.split_once("-->")?.1;
    let as_given = was.text == digest(old) && after.trim().is_empty();
    let text = match pr_checked::renewed(old, checked) {
        Renewed::Yes(text) => text,
        Renewed::Missing if as_given && was.by == By::Worker => pr_checked::below(old, checked),
        Renewed::Missing | Renewed::Theirs => return None,
    };
    let text = text.trim_end();
    // The digest of words that are somebody else's goes on not fitting.
    let sum = if as_given { digest(text) } else { was.text };
    let mark = mark(was.by, &was.title, &sum);
    Some(shown(format!("{text}\n\n{mark}{after}")))
}

/// `gh api`'s path of a PR. Not `gh pr edit`: older versions also ask for Projects (classic), which
/// GitHub removed, and fail after that whatever they were told to change.
pub(super) fn api_path(url: &str) -> String {
    let path = url.trim_start_matches("https://github.com/");
    format!("repos/{}", path.replace("/pull/", "/pulls/"))
}

/// What the check of a task found, for its PR.
struct Checked<'a> {
    text: &'a str,
    ours: bool,
    /// The subject of the PR's first commit.
    first: &'a str,
}

/// Whether the daemon or an agent opened the PR for the task, by the task's notes. One that the
/// person opened themselves gets nothing added. By its number: the repository may have been renamed.
fn opened_by_quoll(c: &Core, task_id: &str, url: &str) -> Result<bool, CaptainError> {
    let events = c.read_events(&ReadEventsParams {
        limit: Some(i64::MAX),
        entity: Some("task".into()),
        entity_id: Some(task_id.to_owned()),
        ..ReadEventsParams::default()
    })?;
    let number = url.rfind("/pull/").map_or(url, |at| &url[at..]);
    Ok(events
        .iter()
        .filter_map(|e| e.payload.get("text")?.as_str())
        .filter(|t| t.contains("PR attached (opened by"))
        .any(|t| t.split_whitespace().any(|w| w.ends_with(number))))
}

impl ShipTrees {
    /// Rewords the open PR at `url`; a part left out stays as it is. `false` when some of its
    /// words are not `by`'s to replace.
    async fn reword(
        &self,
        repo_p: &Path,
        url: &str,
        by: By,
        title: Option<&str>,
        body: Option<&str>,
        checked: Option<&Checked<'_>>,
    ) -> Result<bool, String> {
        let gh = self.gh(repo_p).await;
        let view = ["pr", "view", url, "--json", "title,body"];
        let now = Box::pin(run_gh(&view, &gh)).await;
        if now.code != 0 {
            return Err(now.stderr.trim().to_owned());
        }
        let now: Shown = serde_json::from_str(&now.stdout).map_err(|e| e.to_string())?;
        // The PR opened with the change itself as its title. A subtask added to the finished task
        // made it a tree, and main got the task's name instead (real Claude, 12/25).
        let title = title.filter(|_| checked.is_none_or(|c| c.first != now.title));
        let new = rewritten(&now, by, title, body);
        // Where the whole text is Captain's own, this finds the part as it should be.
        let with = |pr: &Shown| checked.and_then(|c| with_check(pr, c.text, c.ours));
        let new = match new {
            Some((new, kept)) => Some((with(&new).unwrap_or(new), kept)),
            None => with(&now).map(|new| (new, true)),
        };
        let Some((new, kept)) = new else {
            return Ok(false);
        };
        if new.title == now.title && new.body == now.body.replace("\r\n", "\n") {
            return Ok(!kept);
        }
        let (title, body) = (format!("title={}", new.title), format!("body={}", new.body));
        let path = api_path(url);
        let edit = [
            "api", "-X", "PATCH", &path, "-f", &title, "-f", &body, "--silent",
        ];
        let done = Box::pin(run_gh(&edit, &gh)).await;
        if done.code != 0 {
            return Err(done.stderr.trim().to_owned());
        }
        Ok(!kept)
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
        // Without any the title would be the task's, in the person's words. Asked after the text was
        // made: a PR merged in between lost its commits to the default branch, and a merged PR got
        // the task's title and brief (real Claude, 12/25).
        let branch = self.worktrees.branch_of(&task.id);
        let own = self.commits(task, repo_p, &branch, &base.branch).await;
        let own = own.ok();
        if own.as_ref().is_some_and(Vec::is_empty) {
            return;
        }
        let (title, body) = (Some(text.title.as_str()), Some(text.body.as_str()));
        let ours = self.store.query(|c| opened_by_quoll(c, &task.id, url));
        let checked = Checked {
            text: &text.checked,
            ours: ours.unwrap_or(false),
            first: (own.as_ref().and_then(|c| c.first())).map_or("", |c| c.subject.as_str()),
        };
        if let Err(why) = self
            .reword(repo_p, url, By::Captain, title, body, Some(&checked))
            .await
        {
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
        let said = match self
            .reword(repo_p, url, By::Worker, title, body, None)
            .await
        {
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

    fn pr(title: &str, body: &str) -> Shown {
        Shown {
            title: title.into(),
            body: body.into(),
        }
    }

    fn captains(now: &Shown) -> Option<(Shown, bool)> {
        rewritten(now, By::Captain, Some("fix: new"), Some("New.\n"))
    }

    #[test]
    fn a_text_is_the_daemons_until_a_person_changes_it() {
        let body = signed(By::Captain, "fix: a", "One.\n\nTwo.\n");
        let fresh = pr("fix: new", &signed(By::Captain, "fix: new", "New."));
        let all_new = Some((fresh.clone(), false));
        assert_eq!(captains(&pr("fix: a", &body)), all_new);
        assert_eq!(
            captains(&pr("fix: a", &body.replace('\n', "\r\n"))),
            all_new
        );
        assert_eq!(captains(&fresh), all_new, "nothing to change");
        assert_eq!(captains(&pr("fix: a", "One.")), None, "not the daemon's");
        let both = pr("mine", &body.replace("Two", "Three"));
        assert_eq!(captains(&both), None);
        let worker = pr("fix: a", &signed(By::Worker, "fix: a", "One."));
        assert_eq!(captains(&worker), None, "Quoll leaves a worker's words");
        let (now, kept) = rewritten(&worker, By::Worker, None, Some("Two.")).unwrap();
        assert_eq!((now.title.as_str(), kept), ("fix: a", false));
        assert_eq!(now.body, signed(By::Worker, "fix: a", "Two."));
    }

    #[test]
    fn what_the_check_found_goes_below_a_workers_words() {
        let check = |now: &Shown, text: &str| with_check(now, text, true);
        let words = pr("fix: a", &signed(By::Worker, "fix: a", "Mine."));
        let one = check(&words, "One.").unwrap();
        assert!(one.body.starts_with("Mine.\n\n<!--"), "{one:?}");
        let on_github = pr("fix: a", &one.body.replace('\n', "\r\n"));
        let two = check(&on_github, "Two.").unwrap();
        let has = |p: &Shown, t: &str| p.body.contains(t);
        assert!(has(&two, "Two.") && !has(&two, "One."), "{two:?}");
        // Somebody changed the words, or what the check found as well.
        let theirs = pr("fix: a", &two.body.replace("Mine", "Theirs"));
        let three = check(&theirs, "Three.").unwrap();
        assert!(three.body.starts_with("Theirs.") && !has(&three, "Two."));
        let (_, kept) = rewritten(&three, By::Worker, None, Some("New.")).unwrap();
        assert!(kept);
        let both = pr("fix: a", &theirs.body.replace("Two", "Too"));
        assert_eq!(check(&both, "Three."), None);
        // The worker words it anew: the old check was of the old work.
        let (new, _) = rewritten(&two, By::Worker, None, Some("New.")).unwrap();
        assert_eq!(new.body, signed(By::Worker, "fix: a", "New."));
        let taken_out = pr("fix: a", &words.body.replace("Mine", "Theirs"));
        assert_eq!(check(&taken_out, "One."), None);
        assert_eq!(check(&words, ""), None, "no check passed");
    }

    #[test]
    fn a_text_an_agent_wrote_anew_shows_the_check_too() {
        // Captain's words, one sentence of them changed.
        let body = format!("Did it.\n\n{}\n\n_Opened._", pr_checked::part("One."));
        let now = signed(By::Captain, "fix: a", &body).replace("Did it", "Did it well");
        let new = with_check(&pr("fix: a", &now), "Two.", true).unwrap();
        assert!(new.body.starts_with("Did it well.") && new.body.contains("_Opened._"));
        assert!(new.body.contains("Two.") && !new.body.contains("One."));
        // Nothing of the daemon's left.
        let anew = pr("fix: a", "All new.");
        let new = with_check(&anew, "Two.", true).unwrap();
        assert_eq!(new.body, pr_checked::below("All new.", "Two."));
        let again = with_check(&new, "Three.", true).unwrap();
        assert_eq!(again.body, pr_checked::below("All new.", "Three."));
        assert_eq!(with_check(&anew, "Two.", false), None, "the person's PR");
    }

    #[test]
    fn a_title_does_not_begin_to_count_commits() {
        let now = pr(
            "Export the list",
            &signed(By::Captain, "Export the list", "One."),
        );
        let to = |title: &str| {
            let (new, kept) = rewritten(&now, By::Captain, Some(title), Some("Two.")).unwrap();
            assert!(!kept);
            new.title
        };
        assert_eq!(to("Export the list (and 2 more)"), "Export the list");
        assert_eq!(to("Export the list as CSV"), "Export the list as CSV");
    }

    #[test]
    fn a_persons_title_stays_and_the_text_goes_on() {
        let mut now = pr("mine", &signed(By::Captain, "fix: a", "One."));
        for text in ["Two.", "Three."] {
            let new = rewritten(&now, By::Captain, Some("fix: new"), Some(text));
            let (new, kept) = new.unwrap();
            assert!(kept);
            assert_eq!(new.title, "mine");
            assert!(
                new.body.starts_with(&format!("{text}\n\n{MARK}")),
                "{new:?}"
            );
            now = new;
        }
    }

    #[test]
    fn a_persons_text_stays_and_the_title_goes_on() {
        let body = signed(By::Captain, "fix: a", "One.");
        for theirs in [
            body.replace("One.", "My own."),
            format!("{body}\nAnd this."),
        ] {
            let mut now = pr("fix: a", &theirs);
            for title in ["fix: b", "fix: c"] {
                let new = rewritten(&now, By::Captain, Some(title), Some("New."));
                let (new, kept) = new.unwrap();
                assert!(kept);
                assert_eq!(new.title, title);
                let said = |b: &str| (b.contains("My own."), b.contains("And this."));
                assert_eq!(said(&new.body), said(&theirs));
                assert!(!new.body.contains("New."));
                now = new;
            }
        }
    }
}
