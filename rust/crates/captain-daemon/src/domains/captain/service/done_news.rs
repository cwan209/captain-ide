//! "Done" and "its checks still run" in one message made the person look again themselves: half of
//! 18 such messages in a day (real Claude, 12/23), and when the checks had passed nobody said so.
//! Captain hears that a task is done together with the result of its PR's checks, or after a while
//! without one, and then once more when they have passed. Only this news waits, not the task.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use captain_core::domains::captain::CaptainHistoryParams;
use captain_core::{CaptainMessage, CaptainMessageKind, Core, Origin, TaskIntent};
use captain_protocol::CaptainError;
use serde::{Deserialize, Serialize};

use super::Captain;
use super::pr_list::LOOK_BACK;
use super::reviewed::no_answer_yet;
use crate::clock::ms_from_iso;
use crate::domains::asks::goes_on::still_asked;
use crate::domains::git::Worktrees;
use crate::domains::git::repo_guard::repo_dir;
use crate::domains::git::ship::auto_pr;
use crate::domains::git::ship::recheck::pending;
use crate::domains::sources::pr_checks::{has_checks, newest_pr};
use crate::domains::workspace_config::PullRequestMode;
use crate::files::keep_json;
use crate::own_lock::{self, OwnGuard};

const TICK: Duration = Duration::from_secs(5);
/// Shipping opens the PR right after the check. Without one by now, none is coming.
const PR_COMES_MS: i64 = 30_000;
/// Checks that have not passed after a day will not be news any more.
const FORGET_MS: i64 = 24 * 3_600_000;

/// Kept on disk: the news must outlive a restart.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Held {
    /// The plain news.
    text: String,
    since_ms: i64,
    /// Captain knows that the task is done, not that the checks passed.
    told: bool,
    /// No CI looks at its PR: the news waits only while Captain checks again what it merged in
    /// (`git/ship/recheck.rs`).
    #[serde(default)]
    no_ci: bool,
}

/// How the task's PR stands.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Pr {
    None,
    Running(String),
    Failed(String),
    Passed(String),
    /// Merged or closed: the person was there.
    Over,
}

#[derive(Debug, PartialEq, Eq)]
enum Next {
    Wait,
    Drop,
    /// The last word.
    Say(String),
    /// And once more when the checks have passed.
    SayAndFollow(String),
}

/// The same where no CI runs: `open` while something merged in is not checked yet.
fn next_unchecked(held: &Held, age_ms: i64, wait_ms: i64, open: bool) -> Next {
    let plain = &held.text;
    match open {
        false => Next::Say(plain.clone()),
        true if age_ms < wait_ms => Next::Wait,
        true => Next::Say(format!(
            "{plain} Other work was merged into its PR after its check, and the two together are not checked yet: do not call it checked."
        )),
    }
}

/// What to do about `held` now that its PR stands like `pr`.
fn next(held: &Held, age_ms: i64, wait_ms: i64, pr: &Pr) -> Next {
    let plain = &held.text;
    if held.told {
        return match pr {
            Pr::Passed(url) => Next::Say(format!(
                "The checks of {url} have passed; you told the person before that they were not through. {plain}\nBring your list of PRs up to date with it (`capi captain say --pr-list`): the link, and that it can be merged. No other step."
            )),
            Pr::Over => Next::Drop,
            _ if age_ms > FORGET_MS => Next::Drop,
            _ => Next::Wait,
        };
    }
    match pr {
        Pr::Passed(url) => Next::Say(format!("{plain} The checks of its PR passed: {url}")),
        Pr::Over => Next::Say(plain.clone()),
        Pr::None if age_ms >= PR_COMES_MS.min(wait_ms) => Next::Say(plain.clone()),
        Pr::Running(url) if age_ms >= wait_ms => Next::SayAndFollow(format!(
            "{plain} The checks of its PR still run: {url}. You hear when they have passed."
        )),
        Pr::Failed(url) if age_ms >= wait_ms => Next::SayAndFollow(format!(
            "{plain} But the checks of its PR failed: {url}. Its agent gets that, or the person a card: do not call it ready to merge. You hear when they have passed."
        )),
        _ => Next::Wait,
    }
}

/// How the newest PR Captain opened for the task stands, as the sources last saw it, and the commit
/// it was at then.
fn pr_of(c: &Core, task_id: &str) -> Result<(Pr, String), CaptainError> {
    let Some((url, newest)) = newest_pr(c, task_id)? else {
        return Ok((Pr::None, String::new()));
    };
    let head = newest.as_ref().map(|s| s.head_sha.clone());
    let pr = match newest {
        Some(s) if s.state != "OPEN" => Pr::Over,
        Some(s) => match s.checks.as_deref() {
            Some("SUCCESS") => Pr::Passed(url),
            Some("FAILURE" | "ERROR") => Pr::Failed(url),
            _ => Pr::Running(url),
        },
        None => Pr::Running(url),
    };
    Ok((pr, head.unwrap_or_default()))
}

/// The task has commits since that look: the result is about older work, and a merged PR is not
/// the one that brings them (real Claude, 12/23: "passed" one second after a push).
fn outdated(pr: Pr) -> Pr {
    match pr {
        Pr::Passed(url) | Pr::Failed(url) | Pr::Running(url) => Pr::Running(url),
        Pr::Over | Pr::None => Pr::None,
    }
}

/// News that waits, by task.
#[derive(Debug, Default)]
pub(super) struct Waiting {
    news: Mutex<Option<BTreeMap<String, Held>>>,
    worktrees: OnceLock<Arc<Worktrees>>,
}

impl Waiting {
    pub(super) fn worktrees(&self) -> Option<&Arc<Worktrees>> {
        self.worktrees.get()
    }

    fn lock(&self) -> OwnGuard<'_, Option<BTreeMap<String, Held>>> {
        own_lock::lock(&self.news)
    }
}

impl Captain {
    pub fn plug_worktrees(&self, worktrees: &Arc<Worktrees>) {
        let _ = self.done_news.worktrees.set(Arc::clone(worktrees));
    }

    fn with_waiting<T>(&self, f: impl FnOnce(&mut BTreeMap<String, Held>) -> T) -> T {
        let file = self.opts.home.join("captain-done-news.json");
        let mut kept = self.done_news.lock();
        let map = kept.get_or_insert_with(|| {
            let text = std::fs::read_to_string(&file).unwrap_or_default();
            serde_json::from_str(&text).unwrap_or_default()
        });
        let before = map.clone();
        let out = f(map);
        if *map != before
            && let Err(e) = keep_json(&file, map, false)
        {
            tracing::warn!(error = %e, "could not keep Quoll's waiting news");
        }
        out
    }

    /// Whether such news about the task waits.
    pub(super) fn done_is_held(&self, task_id: &str) -> bool {
        self.with_waiting(|w| w.contains_key(task_id))
    }

    /// What the news that a task is done also says: its open question, comments without an answer, and
    /// that the person said to merge it then.
    pub(super) fn left_open(&self, task_id: &str) -> String {
        self.store
            .query(|c| Ok(still_asked(c, task_id)? + &no_answer_yet(c, task_id)?))
            .unwrap_or_default()
            + &self.to_merge(task_id).unwrap_or_default()
    }

    /// Whether the news that a task is done waits for the checks of its PR.
    pub(super) fn hold_done(&self, task_id: &str, text: &str) -> bool {
        if self.opts.done_wait_ms == 0 || auto_pr(&self.rt.config) == PullRequestMode::Off {
            return false;
        }
        let found = self.store.query(|c| {
            let task = c.task_get(task_id)?.task.task;
            // Named by the worktree: a task that names no repository works in the only one.
            let (worked_in, at) = c
                .worktree_for_task(&task.id)?
                .map(|w| (w.repo, w.path))
                .unzip();
            Ok((task.id, task.parent_id, worked_in.or(task.repo), at))
        });
        let Ok((id, None, Some(repo), at)) = found else {
            return false;
        };
        // The person's own checkout can be days behind origin; the task's began at the newest.
        let theirs = repo_dir(Path::new(&self.opts.workspace), &repo);
        let no_ci = !has_checks(&theirs) && !at.is_some_and(|p| has_checks(Path::new(&p)));
        if no_ci && !self.store.query(|c| pending(c, &id)).unwrap_or(false) {
            return false;
        }
        let held = Held {
            text: text.to_owned(),
            since_ms: self.rt.clock.now_ms(),
            told: false,
            no_ci,
        };
        self.with_waiting(|w| w.insert(id, held));
        true
    }

    pub(super) fn start_done_news(self: &Arc<Self>) {
        let me = Arc::downgrade(self);
        let shutdown = self.rt.shutdown.clone();
        let mut advanced = self.rt.clock.advanced();
        let h = tokio::spawn(async move {
            let mut t = tokio::time::interval(TICK);
            loop {
                tokio::select! {
                    () = shutdown.cancelled() => break,
                    _ = t.tick() => {}
                    r = advanced.changed() => if r.is_err() { break },
                }
                let Some(me) = me.upgrade() else { break };
                me.say_done_news().await;
                me.say_list_moved().await;
                me.say_merge_now().await;
            }
        });
        self.keep(h);
    }

    async fn say_done_news(&self) {
        let held = self.with_waiting(|w| w.clone());
        // Off, Captain hears it when it is back.
        if held.is_empty() || self.live().is_none() {
            return;
        }
        let now = self.rt.clock.now_ms();
        for (id, h) in held {
            let open_too = self.left_open(&id);
            let look = self.store.query(|c| {
                let done = c.task_get(&id)?.task.task.intent == TaskIntent::Done;
                // Taken up again, it will be done again.
                let repo = c.worktree_for_task(&id)?.map(|w| w.repo);
                Ok(if done {
                    Some((pr_of(c, &id)?, repo, h.no_ci && pending(c, &id)?))
                } else {
                    None
                })
            });
            let step = match look {
                Ok(Some((_, _, open))) if h.no_ci => {
                    next_unchecked(&h, now - h.since_ms, self.opts.done_wait_ms, open)
                }
                Ok(Some(((pr, seen_at), repo, _))) => {
                    let old = match (self.done_news.worktrees.get(), repo) {
                        (Some(w), Some(repo)) if !seen_at.is_empty() => {
                            w.ahead_of_pr(Path::new(&repo), &id, &seen_at).await
                        }
                        _ => false,
                    };
                    let pr = if old { outdated(pr) } else { pr };
                    next(&h, now - h.since_ms, self.opts.done_wait_ms, &pr)
                }
                Ok(None) => Next::Drop,
                Err(e) => {
                    tracing::warn!(task = id, error = %e, "news about a finished task dropped");
                    Next::Drop
                }
            };
            let (text, then) = match step {
                Next::Wait => continue,
                Next::Drop => (None, None),
                Next::Say(text) => (Some(text), None),
                Next::SayAndFollow(text) => {
                    let told = Held {
                        told: true,
                        ..h.clone()
                    };
                    (Some(text), Some(told))
                }
            };
            if let Some(text) = text
                && !self.tell_kept(&text, &open_too, h.since_ms).await
            {
                continue;
            }
            // Not one that came while Captain was told.
            self.with_waiting(|w| {
                if w.get(&id) == Some(&h) {
                    match then {
                        Some(told) => w.insert(id, told),
                        None => w.remove(&id),
                    };
                }
            });
        }
    }

    /// Tells news that is kept on disk since `since_ms`; the caller forgets it only on true. Forgotten
    /// first, it was lost when the daemon stopped just then, and nobody merged what the person was
    /// promised (exploratory test, 12/25). One that stopped after telling does not tell it twice.
    pub(super) async fn tell_kept(&self, text: &str, more: &str, since_ms: i64) -> bool {
        let page = self.store.query(|c| {
            c.captain_history(&CaptainHistoryParams {
                limit: Some(LOOK_BACK),
                cursor: None,
            })
        });
        let heard = |m: &CaptainMessage| {
            m.kind == CaptainMessageKind::UserText
                && m.body.contains(text)
                && ms_from_iso(&m.created_at).is_some_and(|at| at >= since_ms)
        };
        page.is_ok_and(|p| p.items.iter().any(heard))
            || self.notify(Origin::Agent, &format!("{text}{more}")).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WAIT: i64 = 600_000;

    fn held(told: bool) -> Held {
        Held {
            text: "Task t_1 \"Cart\" is now done (by run r_1).".into(),
            since_ms: 0,
            told,
            no_ci: false,
        }
    }

    #[test]
    fn without_ci_the_news_waits_for_the_check_of_what_was_merged_in() {
        let at = |age: i64, open: bool| next_unchecked(&held(false), age, WAIT, open);
        assert_eq!(at(1000, true), Next::Wait);
        assert_eq!(at(1000, false), Next::Say(held(false).text));
        let Next::Say(late) = at(WAIT, true) else {
            panic!("the time is up");
        };
        assert!(late.contains("do not call it checked"));
    }

    #[test]
    fn done_and_the_checks_are_one_message() {
        let url = || "https://github.com/a/b/pull/1".to_owned();
        let at = |age: i64, pr: &Pr| next(&held(false), age, WAIT, pr);
        assert_eq!(at(1000, &Pr::Running(url())), Next::Wait);
        assert_eq!(
            at(1000, &Pr::Failed(url())),
            Next::Wait,
            "its agent mends it"
        );
        let Next::Say(both) = at(1000, &Pr::Passed(url())) else {
            panic!("said at once");
        };
        assert!(both.contains("is now done") && both.contains("passed: https://"));
        // No PR comes, or the person merged it already.
        assert_eq!(at(1000, &Pr::None), Next::Wait);
        assert_eq!(at(PR_COMES_MS, &Pr::None), Next::Say(held(false).text));
        assert_eq!(at(1000, &Pr::Over), Next::Say(held(false).text));
        for (pr, says) in [
            (Pr::Running(url()), "still run"),
            (Pr::Failed(url()), "failed"),
        ] {
            let Next::SayAndFollow(text) = at(WAIT, &pr) else {
                panic!("the time is up");
            };
            assert!(text.contains(says), "{text}");
        }
    }

    #[test]
    fn one_more_line_when_they_have_passed() {
        let url = || "https://github.com/a/b/pull/1".to_owned();
        let at = |age: i64, pr: &Pr| next(&held(true), age, WAIT, pr);
        assert_eq!(at(WAIT, &Pr::Running(url())), Next::Wait);
        assert_eq!(at(WAIT, &Pr::Failed(url())), Next::Wait);
        assert!(matches!(at(WAIT, &Pr::Passed(url())), Next::Say(t) if t.contains("have passed")));
        assert_eq!(at(WAIT, &Pr::Over), Next::Drop);
        assert_eq!(at(FORGET_MS + 1, &Pr::Running(url())), Next::Drop);
    }

    #[test]
    fn a_repository_without_workflows_has_no_checks() {
        let dir = tempfile::tempdir().unwrap();
        assert!(!has_checks(dir.path()));
        let flows = dir.path().join(".github/workflows");
        std::fs::create_dir_all(&flows).unwrap();
        assert!(!has_checks(dir.path()));
        std::fs::write(flows.join("ci.yml"), "on: push\n").unwrap();
        assert!(has_checks(dir.path()));
    }
}
