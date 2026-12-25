//! "做完不用问我，直接合并", said for a task before it had a PR (Luke 12/25: it holds for that task only).
//! The words are the person's own (`pr_words/when_done.rs`). Here: which task they were said for, and
//! whether its PR is what they meant: done and checked, GitHub's checks green, no conflict, and no
//! commit in it that the check did not see. Where any of it is in doubt, a card asks as always.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use captain_core::domains::captain::CaptainHistoryParams;
use captain_core::domains::wiki::ArtifactListParams;
use captain_core::{
    Ask, AskListParams, AskState, CaptainMessage, CaptainMessageKind, Core, Origin, Task,
    TaskIntent, TaskNode, VerdictResult,
};
use captain_protocol::{CaptainError, ErrorCode};
use serde::Deserialize;

use super::Captain;
use super::pr::{conflict, gh, spoken};
use super::pr_list::LOOK_BACK;
use crate::domains::captain::pr_words::{
    Action, WhenDone, holds_up, is_go_ahead, is_named, merges_when_done, takes_back,
};
use crate::domains::git::ship::recheck::pending;
use crate::domains::sources::pr_checks::has_checks;
use crate::domains::text::clip;

/// How many of their later messages the agent is shown, and how much of each.
const SINCE: usize = 8;
const SINCE_CHARS: usize = 200;

/// Such words, and the task whose PR they are for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Standing {
    /// The message that says it.
    pub message: String,
    pub words: String,
    /// What they wrote since, and on the task: no list of words knows every way to say "not yet".
    since: Vec<String>,
    /// The task that has the PR, and the top one it belongs to.
    task: String,
    pub root: String,
}

/// How the task of such words stands.
pub(super) struct AtCheck {
    pub done: bool,
    passed: bool,
    /// Something was merged into its PR since the check.
    pub unchecked: bool,
    pub repo: Option<String>,
}

pub(super) fn at_check(c: &Core, s: &Standing) -> Result<AtCheck, CaptainError> {
    let last = |id: &str| -> Result<Option<VerdictResult>, CaptainError> {
        Ok(c.verdict_list(id)?.first().map(|v| v.result))
    };
    let is_done = |id: &str| -> Result<bool, CaptainError> {
        Ok(c.task_get(id)?.task.task.intent == TaskIntent::Done)
    };
    let of = [last(&s.task)?, last(&s.root)?];
    let pass = Some(VerdictResult::Pass);
    Ok(AtCheck {
        done: is_done(&s.root)? && is_done(&s.task)?,
        passed: of.contains(&pass) && of.iter().all(|v| v.is_none() || *v == pass),
        unchecked: pending(c, &s.root)?,
        repo: c.worktree_for_task(&s.task)?.map(|w| w.repo),
    })
}

/// The turns whose message Quoll took `task` from, or changed it for, for sure.
fn turns_of<'a>(items: &'a [CaptainMessage], task: &str) -> BTreeSet<&'a str> {
    let rows = [
        format!("task {task} created"),
        format!("task {task} changed"),
    ];
    let of_it = items.iter().filter(|m| {
        m.kind == CaptainMessageKind::Event && m.origin == Origin::User && rows.contains(&m.body)
    });
    of_it.map(|m| m.turn_id.as_str()).collect()
}

/// Whether `task` was there and not over at `at`. One that changed since may have ended before that:
/// it counts, and the words are then not plainly for one task.
fn was_open(task: &Task, at: &str) -> bool {
    let over = matches!(task.intent, TaskIntent::Done | TaskIntent::Cancelled)
        || task.archived_at.is_some();
    task.created_at.as_str() < at && !(over && task.updated_at.as_str() < at)
}

/// The person's message that says to merge the PR of `root` once that is done, when it holds still.
/// `tops`: every top-level task. `beside`: what else they said about the task.
fn said_for<'a>(
    items: &'a [CaptainMessage],
    root: &str,
    tops: &[&Task],
    beside: &[String],
) -> Option<&'a CaptainMessage> {
    let mine: Vec<&CaptainMessage> = items.iter().filter(|m| spoken(m, items)).collect();
    let turns = turns_of(items, root);
    // One message for two tasks does not say which of them.
    let shared: BTreeSet<&str> = (tops.iter())
        .filter(|t| t.id != root)
        .flat_map(|t| turns_of(items, &t.id))
        .collect();
    let of_turn = |m: &CaptainMessage| {
        let turn = m.turn_id.as_str();
        turns.contains(turn) && !shared.contains(turn)
    };
    let alone = |m: &CaptainMessage| {
        let at = m.created_at.as_str();
        let open: Vec<&str> = (tops.iter())
            .filter(|t| was_open(t, at))
            .map(|t| t.id.as_str())
            .collect();
        !shared.contains(m.turn_id.as_str()) && open == [root]
    };
    let is_for = |i: usize| {
        let m = mine[i];
        match merges_when_done(&m.body) {
            None => false,
            // Talked over first, the task is made on their "好" to that.
            Some(WhenDone::WithWish) => {
                of_turn(m)
                    || (!shared.contains(m.turn_id.as_str())
                        && mine
                            .get(i + 1)
                            .is_some_and(|next| of_turn(next) && is_go_ahead(&next.body)))
            }
            Some(WhenDone::Alone) => of_turn(m) || alone(m),
        }
    };
    let at = (0..mine.len()).rev().find(|i| is_for(*i))?;
    let held = mine.iter().skip(at + 1).any(|m| holds_up(&m.body))
        || beside.iter().any(|words| holds_up(words));
    (!held).then(|| mine[at])
}

fn root_of<'a>(nodes: &'a BTreeMap<&str, &TaskNode>, id: &str) -> Option<&'a Task> {
    let mut at = &nodes.get(id)?.task;
    // A loop in bad data must end.
    for _ in 0..64 {
        let Some(up) = &at.parent_id else {
            return Some(at);
        };
        at = &nodes.get(up.as_str())?.task;
    }
    None
}

/// The words that hold for the PR at `url`, which Quoll opened for a task.
pub(super) fn standing(c: &Core, url: &str) -> Result<Option<Standing>, CaptainError> {
    let prs = c.artifact_list(&ArtifactListParams {
        kind: Some("pr".into()),
        ..ArtifactListParams::default()
    })?;
    let of_it: BTreeSet<&str> = (prs.iter())
        .filter(|a| a.created_by == "system" && a.ref_ == url)
        .map(|a| a.task_id.as_str())
        .collect();
    let [task] = of_it.into_iter().collect::<Vec<_>>()[..] else {
        return Ok(None);
    };
    let all = c.task_nodes()?;
    let nodes: BTreeMap<&str, &TaskNode> = all.values().map(|n| (n.task.id.as_str(), n)).collect();
    let Some(root) = root_of(&nodes, task) else {
        return Ok(None);
    };
    let tops: Vec<&Task> = (nodes.values())
        .map(|n| &n.task)
        .filter(|t| t.parent_id.is_none())
        .collect();
    let page = c.captain_history(&CaptainHistoryParams {
        limit: Some(LOOK_BACK),
        cursor: None,
    })?;
    // The approved text of a task counts as theirs there, and may well be about merging something.
    let texts: BTreeSet<String> = (nodes.values())
        .map(|n| format!("{}\n{}", n.task.brief, n.task.acceptance))
        .collect();
    let mut beside = c.persons_words(&root.id)?;
    beside.retain(|w| !texts.contains(w));
    let Some(m) = said_for(&page.items, &root.id, &tops, &beside) else {
        return Ok(None);
    };
    let later = page.items.iter().skip_while(|i| i.id != m.id).skip(1);
    let since: Vec<String> = later
        .filter(|i| spoken(i, &page.items))
        .map(|i| i.body.clone())
        .chain(beside.iter().filter(|w| **w != m.body).cloned())
        .collect();
    // A card on this PR that they answered with anything but "merge".
    let cards = c.ask_all(&AskListParams {
        state: Some(AskState::Answered),
        route_to: Some("user".into()),
        ..AskListParams::default()
    })?;
    let no = |a: &Ask| {
        let answer = a.answer.as_deref().unwrap_or_default();
        a.answered_at.as_ref() > Some(&m.created_at)
            && is_named(&a.body, url)
            && takes_back(answer, Action::Merge)
    };
    Ok((!cards.iter().any(no)).then(|| Standing {
        message: m.id.clone(),
        words: m.body.clone(),
        since,
        task: task.to_owned(),
        root: root.id.clone(),
    }))
}

/// Their newest words since the order, for the agent to judge: a card when they hold it up.
fn since(words: &[String]) -> String {
    if words.is_empty() {
        return String::new();
    }
    let newest = words.iter().rev().take(SINCE).rev();
    let lines: Vec<String> = newest
        .map(|w| w.split_whitespace().collect::<Vec<_>>().join(" "))
        .map(|w| format!("- {}", clip(&w, SINCE_CHARS)))
        .collect();
    format!(
        "\nBut read what they wrote since. When any of it, in whatever words, wants this looked at first, held, merged by themselves or not merged, do not merge: ask on a card.\n{}\n",
        lines.join("\n")
    )
}

/// GitHub's word on one check: of its own kind, or a commit status.
#[derive(Debug, Deserialize)]
struct Check {
    conclusion: Option<String>,
    state: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Now {
    head_ref_oid: String,
    #[serde(default)]
    mergeable: String,
    #[serde(default)]
    review_decision: Option<String>,
    #[serde(default)]
    status_check_rollup: Option<Vec<Check>>,
}

/// Why the PR is not to be merged yet as GitHub has it. `ci`: its repository has checks.
fn not_yet(now: &Now, ci: bool) -> Option<&'static str> {
    let checks = now.status_check_rollup.as_deref().unwrap_or_default();
    let word = |c: &Check| {
        let said = c.conclusion.as_deref().filter(|w| !w.is_empty());
        said.or(c.state.as_deref()).unwrap_or_default().to_owned()
    };
    let is = |c: &Check, words: &[&str]| words.contains(&word(c).as_str());
    let good = |c: &Check| is(c, &["SUCCESS", "NEUTRAL", "SKIPPED"]);
    if now.mergeable == "CONFLICTING" {
        Some("it has conflicts, which Quoll sees to")
    } else if now.review_decision.as_deref() == Some("CHANGES_REQUESTED") {
        Some("a reviewer asked for changes")
    } else if checks.iter().any(|c| is(c, &["", "PENDING", "EXPECTED"]))
        || (ci && checks.is_empty())
    {
        Some("its checks still run")
    } else if !checks.iter().all(good) {
        Some("its checks failed")
    } else {
        None
    }
}

impl Captain {
    /// The person's words that ask to merge the PR at `url` when its task is done.
    pub(super) fn when_done(&self, url: &str) -> Result<Option<Standing>, CaptainError> {
        self.store.query(|c| standing(c, url))
    }

    /// Refuses to merge the PR at `url` for such words until its task is done and checked, and
    /// GitHub has nothing against it.
    pub(super) async fn ready_for(
        &self,
        s: &Standing,
        url: &str,
        head: &str,
    ) -> Result<(), CaptainError> {
        let wait = |why: &str| {
            self.merge_later(url, &s.root);
            Err(conflict(format!(
                "not merged yet: {why}. The person's words hold: no card. You hear when nothing is in the way any more; run this again then"
            )))
        };
        let AtCheck {
            done,
            passed,
            unchecked,
            repo,
        } = self.store.query(|c| at_check(c, s))?;
        if !done || unchecked {
            return wait("its task is not done and checked");
        }
        let (Some(repo), true) = (repo, passed) else {
            return Err(CaptainError::new(
                ErrorCode::Forbidden,
                "Not done: the task did not pass its check, and the person's words are for one that did. Ask them on a card",
            ));
        };
        let fields = "headRefOid,mergeable,reviewDecision,statusCheckRollup";
        let out = gh(&["pr", "view", url, "--json", fields]).await?;
        let now: Now = serde_json::from_str(&out.stdout).map_err(|_| {
            CaptainError::new(ErrorCode::Internal, "GitHub's answer could not be read")
        })?;
        if let Some(why) = not_yet(&now, has_checks(Path::new(&repo))) {
            return wait(why);
        }
        let worktrees = self.done_news.worktrees();
        let ours = match worktrees {
            Some(w) => w.is_tip(Path::new(&repo), &s.task, &now.head_ref_oid).await,
            None => false,
        };
        if !ours || now.head_ref_oid != head {
            return Err(CaptainError::new(
                ErrorCode::Forbidden,
                "Not done: the PR is at another commit than the one that was checked. Ask the person on a card",
            ));
        }
        Ok(())
    }

    /// What the news that a finished task is done also says, when its PRs are to be merged now.
    pub(super) fn to_merge(&self, task_id: &str) -> Result<String, CaptainError> {
        let found = self.store.query(|c| {
            if c.task_get(task_id)?.task.task.parent_id.is_some() {
                return Ok(Vec::new());
            }
            let prs = c.artifact_list(&ArtifactListParams {
                root_id: Some(task_id.to_owned()),
                kind: Some("pr".into()),
                ..ArtifactListParams::default()
            })?;
            let mut found = Vec::new();
            for a in prs.iter().filter(|a| a.created_by == "system") {
                found.extend(standing(c, &a.ref_)?.map(|s| (a.ref_.clone(), s)));
            }
            Ok(found)
        })?;
        let Some((_, said)) = found.first() else {
            return Ok(String::new());
        };
        let since = since(&said.since);
        let words = said.words.replace('\'', "'\\''");
        let runs: Vec<String> = (found.iter().rev())
            .map(|(url, _)| format!("capi captain pr merge {url} --words '{words}'"))
            .collect();
        Ok(format!(
            "\nThe person said to merge it when it is done, without asking them. So do not ask and do not list it as waiting for them, whatever else stands here.{since} Once its checks have passed, run:\n{}",
            runs.join("\n")
        ))
    }
}

#[cfg(test)]
#[path = "pr_when_done_tests.rs"]
mod tests;
