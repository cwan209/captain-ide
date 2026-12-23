//! `task.prs`: the PRs of a task and those under it, with what Captain is doing about each. Read
//! from what is recorded already (artifacts, the last poll, `subscription.fired` events, open cards),
//! so it is the same after a daemon restart.

use std::collections::{BTreeMap, HashSet};

use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{
    Ask, AskKind, AskListParams, AskState, Core, ItemState, ReadEventsParams, Run, RunListParams,
    RunState, Source, SourceState,
};
use captain_protocol::{AskReason, CaptainError};
use serde::Serialize;
use serde_json::Value;

use super::pr_links::prs_in;
use crate::domains::git::ship::UNVERIFIED_MARK;
use crate::domains::git::ship::outgrown::sent_back;
use crate::domains::sources::pr_status::{PrStatus, pr_status_of};

/// What a PR needs someone for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Need {
    Ci,
    Conflict,
    Review,
    Comment,
    Approved,
}

impl Need {
    /// From an observation key (`github_pr::diff`).
    fn of_key(key: &str) -> Option<Self> {
        Some(match key.split('@').next()? {
            "ci_failed" => Self::Ci,
            "conflict" => Self::Conflict,
            "changes_requested" => Self::Review,
            "comment" | "review" => Self::Comment,
            "approved" => Self::Approved,
            _ => return None,
        })
    }

    /// The word shipping notes for it.
    const fn trouble(self) -> Option<&'static str> {
        match self {
            Self::Ci => Some("CI"),
            Self::Conflict => Some("conflict"),
            Self::Review => Some("review"),
            Self::Comment | Self::Approved => None,
        }
    }

    /// From the first line of a card about a PR, which holds the change's summary.
    fn of_card(line: &str) -> Option<Self> {
        [
            (": CI failed on ", Self::Ci),
            (": conflicts with its base", Self::Conflict),
            (": changes requested", Self::Review),
            (": approved", Self::Approved),
            (": new comment by @", Self::Comment),
            (": new review by @", Self::Comment),
        ]
        .into_iter()
        .find_map(|(words, need)| line.contains(words).then_some(need))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum State {
    None,
    Watching,
    Told,
    Working,
    You,
    Nobody,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Doing {
    pub state: State,
    pub about: Option<Need>,
    pub run_id: Option<String>,
    pub ask_id: Option<String>,
}

impl Doing {
    const fn new(state: State, about: Option<Need>) -> Self {
        Self {
            state,
            about,
            run_id: None,
            ask_id: None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskPr {
    pub task_id: String,
    pub url: String,
    pub key: Option<String>,
    pub title: Option<String>,
    pub status: Option<PrStatus>,
    pub polled_at: Option<String>,
    pub source_state: Option<SourceState>,
    pub source_error: Option<String>,
    pub doing: Doing,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Step {
    Push,
    Open,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedPr {
    pub task_id: String,
    pub ask_id: String,
    pub step: Step,
    pub branch: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct TaskPrs {
    pub items: Vec<TaskPr>,
    pub failed: Vec<FailedPr>,
}

/// `git` can print pages; the card has all of it.
const REASON_MAX: usize = 500;

/// The card `git/ship.rs` raises when a finished task's branch did not become a PR.
fn failed(ask: &Ask) -> Option<FailedPr> {
    if ask.kind != AskKind::Event || ask.author != "system" {
        return None;
    }
    let text = [" passed verification. ", UNVERIFIED_MARK]
        .iter()
        .find_map(|m| Some(ask.body.split_once(m)?.1))?;
    let (step, branch, reason) = if let Some(rest) = text.strip_prefix("Could not push ") {
        let (branch, why) = rest.split_once(" to origin: ")?;
        (Step::Push, branch, why)
    } else {
        let rest = text.strip_prefix("Pushed ")?;
        let (branch, why) = rest.split_once(", but gh could not open a PR: ")?;
        (Step::Open, branch, why)
    };
    Some(FailedPr {
        task_id: ask.task_id.clone()?,
        ask_id: ask.id.clone(),
        step,
        branch: branch.to_owned(),
        reason: reason.chars().take(REASON_MAX).collect(),
    })
}

/// What an open PR's last poll says someone has to fix, the most pressing first.
fn problems(s: &PrStatus) -> Vec<Need> {
    [
        (s.mergeable == "CONFLICTING", Need::Conflict),
        (
            matches!(s.checks.as_deref(), Some("FAILURE" | "ERROR")),
            Need::Ci,
        ),
        (
            s.review.as_deref() == Some("CHANGES_REQUESTED"),
            Need::Review,
        ),
    ]
    .into_iter()
    .filter_map(|(is, need)| is.then_some(need))
    .collect()
}

/// A change an agent was told to handle.
struct Told {
    seq: i64,
    about: Need,
    run_id: String,
}

/// What everything about one task's PRs is read from.
struct Reader<'a> {
    core: &'a Core,
    polled: Vec<(Source, BTreeMap<String, ItemState>)>,
    /// Open cards for the person.
    asks: Vec<Ask>,
    /// Why the last look at a PR brought nothing.
    unread: &'a dyn Fn(&str) -> Option<String>,
}

impl Reader<'_> {
    /// The freshest look any source had at `key`.
    fn sighting(&self, key: &str) -> Option<(&Source, &ItemState)> {
        self.polled
            .iter()
            .filter_map(|(s, items)| Some((s, items.get(key)?)))
            .max_by(|a, b| a.1.polled_at.cmp(&b.1.polled_at))
    }

    /// Subscriptions put the PR's URL on the second line of their cards, shipping on the last.
    fn card(&self, url: &str) -> Option<&Ask> {
        self.asks.iter().find(|a| {
            a.kind == AskKind::Event
                && (a.author.starts_with("source:") && a.body.lines().nth(1) == Some(url)
                    || a.is_for(AskReason::PrNeedsYou) && a.body.lines().any(|l| l == url))
        })
    }

    /// The last change of the PR an agent of `task_id` was told to handle and that still stands.
    /// A comment has no state on GitHub: it counts until something newer comes.
    fn told(
        &self,
        task_id: &str,
        key: &str,
        problems: &[Need],
    ) -> Result<Option<Told>, CaptainError> {
        let mut last: Option<Told> = None;
        for w in self.core.watch_list(Some(task_id))? {
            let events = self.core.read_events(&ReadEventsParams {
                limit: Some(i64::MAX),
                entity: Some("subscription".into()),
                entity_id: Some(w.id),
                ..ReadEventsParams::default()
            })?;
            for e in events.iter().filter(|e| e.kind == "subscription.fired") {
                let text = |k: &str| e.payload.get(k).and_then(Value::as_str);
                let Some(about) = text("observationKey").and_then(Need::of_key) else {
                    continue;
                };
                let stands = about == Need::Comment || problems.contains(&about);
                if text("itemKey") != Some(key) || !stands {
                    continue;
                }
                let run_id = e
                    .payload
                    .get("actions")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(Value::as_str)
                    .find_map(|a| {
                        a.strip_prefix("wake_run:")
                            .or_else(|| a.strip_prefix("wake_leader:"))
                    });
                if let Some(run_id) = run_id
                    && last.as_ref().is_none_or(|l| l.seq < e.seq)
                {
                    last = Some(Told {
                        seq: e.seq,
                        about,
                        run_id: run_id.to_owned(),
                    });
                }
            }
        }
        Ok(last)
    }

    /// The run itself while it lives, else the one that carries its session on.
    fn live(&self, run_id: &str) -> Result<Option<Run>, CaptainError> {
        let Ok(told) = self.core.run_get(run_id) else {
            return Ok(None);
        };
        if told.run.state.is_live() {
            return Ok(Some(told.run));
        }
        let Some(task_id) = told.run.task_id else {
            return Ok(None);
        };
        let live = self.core.run_list(&RunListParams {
            task_id: Some(task_id),
            live: Some(true),
            ..RunListParams::default()
        })?;
        Ok(live
            .items
            .into_iter()
            .find(|r| r.role == told.run.role && r.trial_id.is_none()))
    }

    /// A finished task's PR that shipping gave back to its agent. No subscription fired for it.
    fn mended(&self, task_id: &str, problems: &[Need]) -> Result<Option<Doing>, CaptainError> {
        let events = self.core.read_events(&ReadEventsParams {
            limit: Some(i64::MAX),
            entity: Some("task".into()),
            entity_id: Some(task_id.to_owned()),
            ..ReadEventsParams::default()
        })?;
        let log: Vec<String> = events
            .iter()
            .filter(|e| e.kind == "task.logged")
            .filter_map(|e| {
                let text = |k: &str| e.payload.get(k).and_then(Value::as_str);
                Some(format!("{}: {}", text("kind")?, text("text")?))
            })
            .collect();
        let sent: Vec<(Need, Option<bool>)> = problems
            .iter()
            .map(|&n| (n, n.trouble().and_then(|word| sent_back(&log, word))))
            .collect();
        let Some(&(about, _)) = sent.iter().find(|(_, pushed)| *pushed == Some(false)) else {
            // Its work is on the PR: now the reviewer looks again, or the checks run.
            let answered = sent
                .last()
                .filter(|_| sent.iter().all(|(_, p)| p.is_some()));
            return Ok(answered.map(|&(about, _)| Doing::new(State::Watching, Some(about))));
        };
        // Whoever has it now: its agent, or the verifier after it.
        let live = self.core.run_list(&RunListParams {
            task_id: Some(task_id.to_owned()),
            live: Some(true),
            ..RunListParams::default()
        })?;
        let busy = |r: &Run| matches!(r.state, RunState::Working | RunState::WaitingPermission);
        let mut runs = live.items.into_iter().filter(|r| r.trial_id.is_none());
        let on_it = runs.find(busy);
        let state = on_it.as_ref().map_or(State::Told, |_| State::Working);
        Ok(Some(Doing {
            run_id: on_it.map(|r| r.id),
            ..Doing::new(state, Some(about))
        }))
    }

    fn doing(
        &self,
        task_id: &str,
        (url, key): (&str, &str),
        status: Option<&PrStatus>,
        followed: bool,
    ) -> Result<Doing, CaptainError> {
        let Some(status) = status.filter(|s| s.state == "OPEN") else {
            return Ok(Doing::new(State::None, None));
        };
        if let Some(ask) = self.card(url) {
            let about = ask.body.lines().next().and_then(Need::of_card);
            let about = about.or_else(|| problems(status).first().copied());
            return Ok(Doing {
                ask_id: Some(ask.id.clone()),
                ..Doing::new(State::You, about)
            });
        }
        let problems = problems(status);
        if let Some(told) = self.told(task_id, key, &problems)?
            && let Some(run) = self.live(&told.run_id)?
        {
            let busy = matches!(run.state, RunState::Working | RunState::WaitingPermission);
            // An agent that is done with its turn has read the comment.
            if busy || told.about != Need::Comment {
                let state = if busy { State::Working } else { State::Told };
                return Ok(Doing {
                    run_id: Some(run.id),
                    ..Doing::new(state, Some(told.about))
                });
            }
        }
        if let Some(doing) = self.mended(task_id, &problems)? {
            return Ok(doing);
        }
        Ok(match problems.first() {
            Some(need) => Doing::new(State::Nobody, Some(*need)),
            None if followed => Doing::new(State::Watching, None),
            None => Doing::new(State::None, None),
        })
    }

    fn pr(
        &self,
        task_id: &str,
        url: String,
        key: Option<String>,
        named: Option<String>,
    ) -> Result<TaskPr, CaptainError> {
        let seen = key.as_deref().and_then(|k| self.sighting(k));
        let status = seen.and_then(|(_, it)| pr_status_of(&it.snapshot));
        let title = seen
            .and_then(|(_, it)| it.snapshot.get("title")?.as_str())
            .filter(|t| !t.is_empty())
            .map(str::to_owned)
            // An artifact Captain adds is titled with the key.
            .or_else(|| named.filter(|n| Some(n) != key.as_ref()));
        let doing = match &key {
            Some(k) => self.doing(
                task_id,
                (&url, k),
                status.as_ref(),
                seen.is_some_and(|(s, _)| s.enabled),
            )?,
            None => Doing::new(State::None, None),
        };
        let (source_state, source_error) = match (seen, &key) {
            (Some((s, _)), _) => (Some(s.state), s.last_error.clone()),
            // The daemon may have restarted since: the source still says why it fails.
            (None, Some(k)) => (self.unread)(k)
                .or_else(|| self.polled.iter().find_map(|(s, _)| s.last_error.clone()))
                .map_or((None, None), |why| (Some(SourceState::Error), Some(why))),
            (None, None) => (None, None),
        };
        Ok(TaskPr {
            task_id: task_id.to_owned(),
            url,
            key,
            title,
            status,
            polled_at: seen.map(|(_, it)| it.polled_at.clone()),
            source_state,
            source_error,
            doing,
        })
    }
}

/// `task.prs` for `id`, newest PR first. `unread`: why the last look at a PR brought nothing.
pub fn task_prs(
    core: &Core,
    id: &str,
    unread: &dyn Fn(&str) -> Option<String>,
) -> Result<TaskPrs, CaptainError> {
    let id = core.task_get(id)?.task.task.id;
    let asks = core
        .ask_list(&AskListParams {
            state: Some(AskState::Open),
            route_to: Some("user".into()),
            limit: Some(500),
            ..AskListParams::default()
        })?
        .items;
    let tree: HashSet<String> = core
        .task_tree(&captain_core::TaskTreeParams {
            root_id: Some(id.clone()),
            ..captain_core::TaskTreeParams::default()
        })?
        .nodes
        .into_iter()
        .map(|n| n.task.id)
        .collect();
    let failed = asks
        .iter()
        .filter_map(failed)
        .filter(|f| tree.contains(&f.task_id))
        .collect();
    let mut prs = core.artifact_list(&ArtifactListParams {
        root_id: Some(id),
        kind: Some("pr".into()),
        ..ArtifactListParams::default()
    })?;
    // One PR named by two tasks is the first one's: a leader may note its worker's.
    prs.reverse();
    let mut seen = HashSet::new();
    let mut items = Vec::new();
    let mut polled = Vec::new();
    if !prs.is_empty() {
        for s in core.source_list()? {
            let its = core.source_items(&s.id)?;
            polled.push((s, its));
        }
    }
    let reader = Reader {
        core,
        polled,
        asks,
        unread,
    };
    for a in prs {
        if !a.ref_.starts_with("https://") {
            continue;
        }
        let (key, url) = match prs_in(&a.ref_).into_iter().next() {
            Some((key, url)) => (Some(key), url),
            None => (None, a.ref_),
        };
        if seen.insert(key.clone().unwrap_or_else(|| url.clone())) {
            items.push(reader.pr(&a.task_id, url, key, a.title)?);
        }
    }
    items.reverse();
    Ok(TaskPrs { items, failed })
}
